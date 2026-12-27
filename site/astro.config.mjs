import { defineConfig } from 'astro/config';

export default defineConfig({
  site: 'https://wa.zar.software',
  i18n: { locales: ['en', 'es'], defaultLocale: 'en' },
  devToolbar: { enabled: false },
});
