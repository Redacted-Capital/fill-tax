//! Flattens top-level and inner instructions into one ordered list of invocations with parent
//! links, rebuilt from each inner instruction's stack height.

use crate::view::{Instr, TxView};

#[derive(Clone, Debug)]
pub struct Invocation<'a> {
    /// Position in flattened order: top-level instruction i, then its inner instructions.
    pub ord: u16,
    /// Index of the top-level instruction this belongs to.
    pub top: u16,
    pub depth: u32,
    pub parent: Option<u16>,
    pub program_idx: u8,
    pub accounts: &'a [u8],
    pub data: &'a [u8],
}

pub fn flatten(view: &TxView) -> Vec<Invocation<'_>> {
    flatten_parts(&view.instructions, &view.inner)
}

pub fn flatten_parts<'a>(instructions: &'a [Instr], inner: &'a [crate::view::InnerGroup]) -> Vec<Invocation<'a>> {
    let mut out = Vec::with_capacity(instructions.len() * 4);
    for (i, ix) in instructions.iter().enumerate() {
        let top_ord = out.len() as u16;
        out.push(Invocation {
            ord: top_ord,
            top: i as u16,
            depth: 1,
            parent: None,
            program_idx: ix.program_idx,
            accounts: &ix.accounts,
            data: &ix.data,
        });
        // stack[d] = ord of the latest invocation at depth d+1
        let mut stack: Vec<u16> = vec![top_ord];
        for group in inner.iter().filter(|g| g.index as usize == i) {
            for ix in &group.instructions {
                let depth = ix.stack_height.unwrap_or(2).max(2);
                stack.truncate((depth - 1) as usize);
                let parent = stack.last().copied().unwrap_or(top_ord);
                let ord = out.len() as u16;
                out.push(Invocation {
                    ord,
                    top: i as u16,
                    depth,
                    parent: Some(parent),
                    program_idx: ix.program_idx,
                    accounts: &ix.accounts,
                    data: &ix.data,
                });
                stack.push(ord);
            }
        }
    }
    out
}

/// True if `ord` is `ancestor` or sits below it.
pub fn is_within(invs: &[Invocation<'_>], mut ord: u16, ancestor: u16) -> bool {
    loop {
        if ord == ancestor {
            return true;
        }
        match invs.get(ord as usize).and_then(|i| i.parent) {
            Some(p) => ord = p,
            None => return false,
        }
    }
}
