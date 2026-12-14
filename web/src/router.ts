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

router.afterEach((to) => {
  document.title = to.meta.title ? `${to.meta.title} · Fill Tax` : 'Fill Tax'
})

export default router
