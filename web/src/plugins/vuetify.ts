// Theme as in sol-explorer's frontend: dark, Solana purple and green.
import 'vuetify/styles'
import { createVuetify } from 'vuetify'
import { aliases, mdi } from 'vuetify/iconsets/mdi'

export const vuetify = createVuetify({
  icons: { defaultSet: 'mdi', aliases, sets: { mdi } },
  theme: {
    defaultTheme: 'dark',
    themes: {
      dark: {
        colors: {
          background: '#121212',
          surface: '#1E1E1E',
          primary: '#9945FF',
          secondary: '#14F195',
        },
      },
    },
  },
  defaults: {
    VCard: { variant: 'flat', rounded: 'lg' },
    VBtn: { variant: 'flat' },
  },
})
