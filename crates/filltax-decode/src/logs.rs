//! Parses raw log lines into the event-bearing lines we keep, each tied to the invocation
//! that emitted it.
//!
//! Every program invocation logs `Program <id> invoke [<depth>]`. We walk those lines
//! alongside the flattened instruction list, matching by program and depth, so that a
//! program which doesn't log an invoke line (a precompile, say) can't shift the mapping.

use crate::pubkey::Pubkey;
use crate::tree::Invocation;
use crate::view::{EventLog, LogKind};
use base64::Engine;

pub struct ParsedLogs {
    pub events: Vec<EventLog>,
    pub truncated: bool,
}

pub fn parse_logs(lines: &[String], invs: &[Invocation<'_>], keys: &[Pubkey]) -> ParsedLogs {
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut events = Vec::new();
    let mut truncated = false;
    let mut next_inv = 0usize; // next invocation in flattened order to match
    let mut stack: Vec<Option<u16>> = Vec::new(); // matched invocation ord per depth

    for line in lines {
        if let Some(rest) = line.strip_prefix("Program ") {
            if let Some((id, tail)) = rest.split_once(' ') {
                if let Some(depth_str) = tail.strip_prefix("invoke [").and_then(|t| t.strip_suffix(']')) {
                    let depth: u32 = depth_str.parse().unwrap_or(0);
                    let program: Option<Pubkey> = id.parse().ok();
                    // find the next invocation with this program at this depth
                    let mut matched = None;
                    let mut j = next_inv;
                    while j < invs.len() {
                        let inv = &invs[j];
                        let p = keys.get(inv.program_idx as usize);
                        if inv.depth == depth && p.is_some() && p == program.as_ref() {
                            matched = Some(inv.ord);
                            next_inv = j + 1;
                            break;
                        }
                        // never skip past an invocation of a shallower depth than this one
                        if inv.depth < depth {
                            break;
                        }
                        j += 1;
                    }
                    stack.truncate(depth.saturating_sub(1) as usize);
                    stack.push(matched);
                    continue;
                }
                if tail == "success" || tail.starts_with("failed") {
                    stack.pop();
                    continue;
                }
            }
            if let Some(payload) = rest.strip_prefix("data: ") {
                if let Some(Some(ord)) = stack.last() {
                    let mut data = Vec::new();
                    for part in payload.split(' ') {
                        if let Ok(mut d) = b64.decode(part) {
                            data.append(&mut d);
                        }
                    }
                    events.push(EventLog { invocation: *ord, kind: LogKind::ProgramData, data });
                }
                continue;
            }
            if let Some(payload) = rest.strip_prefix("log: ray_log: ") {
                if let (Some(Some(ord)), Ok(data)) = (stack.last(), b64.decode(payload.trim())) {
                    events.push(EventLog { invocation: *ord, kind: LogKind::RayLog, data });
                }
                continue;
            }
        } else if line.starts_with("Log truncated") {
            truncated = true;
            break;
        }
    }
    ParsedLogs { events, truncated }
}
