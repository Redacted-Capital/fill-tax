import { createRouter, createWebHistory } from 'vue-router'

const router = createRouter({
  history: createWebHistory(),
  routes: [
    { path: '/', name: 'check', component: () => import('./views/CheckView.vue'), meta: { title: 'Pre-trade check' } },
    { path: '/index', name: 'index', component: () => import('./views/IndexView.vue'), meta: { title: 'Cost index' } },
    { path: '/token/:mint', name: 'token', component: () => import('./views/TokenView.vue'), meta: { title: 'Token' } },
    { path: '/routes', name: 'routes', component: () => import('./views/RoutesView.vue'), meta: { title: 'Routes and DEXes' } },
    { path: '/fills', name: 'fills', component: () => import('./views/FillsView.vue'), meta: { title: 'Fills' } },
    { path: '/sandwiches', name: 'sandwiches', component: () => import('./views/SandwichesView.vue'), meta: { title: 'Sandwiches' } },
    { path: '/trust', name: 'trust', component: () => import('./views/TrustView.vue'), meta: { title: 'Cross-check' } },
    { path: '/method', name: 'method', component: () => import('./views/MethodView.vue'), meta: { title: 'Method' } },
    { path: '/:rest(.*)*', redirect: '/' },
  ],
  scrollBehavior: () => ({ top: 0 }),
})

// A tab opened before a deploy asks for page code from the build before; if that fails to load,
// load the page again, once a minute at most, so it comes up on the new build instead of blank.
function reloadOnce(path: string) {
  const key = 'filltax-reloaded-at'
  if (Date.now() - Number(sessionStorage.getItem(key) ?? 0) < 60_000) return
  sessionStorage.setItem(key, String(Date.now()))
  window.location.assign(path)
}
router.onError((err, to) => {
  const msg = String((err as Error)?.message)
  if (/dynamically imported module|module script|Importing a module|Unable to preload/i.test(msg)) reloadOnce(to.fullPath)
})

router.afterEach((to) => {
  document.title = to.meta.title ? `${to.meta.title} · Fill Tax` : 'Fill Tax'
})

export default router
