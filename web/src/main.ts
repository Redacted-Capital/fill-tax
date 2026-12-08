import { createApp } from 'vue'
import '@fontsource/inter/400.css'
import '@fontsource/inter/500.css'
import '@fontsource/inter/600.css'
import '@fontsource/inter/700.css'
import '@fontsource/jetbrains-mono/400.css'
import '@mdi/font/css/materialdesignicons.css'
import { vuetify } from './plugins/vuetify'
import router from './router'
import App from './App.vue'
import './style.css'

createApp(App).use(vuetify).use(router).mount('#app')
