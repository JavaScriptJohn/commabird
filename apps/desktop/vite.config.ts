import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { fileURLToPath } from 'url';

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1468, strictPort: true },
  build: {
    target: 'chrome110',
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL('./index.html', import.meta.url)),
        pill: fileURLToPath(new URL('./pill.html', import.meta.url)),
        picker: fileURLToPath(new URL('./picker.html', import.meta.url)),
        callcard: fileURLToPath(new URL('./callcard.html', import.meta.url)),
      },
    },
  },
});
