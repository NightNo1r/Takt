import type { Root } from 'postcss';
import { defineConfig } from 'vite';
import { viteAliases } from './vite.aliases';
import { stripFontsourceWoffFallbacks } from './vite.stripWoffFallbackPlugin';

// https://vitejs.dev/config
export default defineConfig(async () => {
  const react = (await import('@vitejs/plugin-react-swc')).default;
  // eslint-disable-next-line import/no-unresolved
  const tailwind = (await import('@tailwindcss/vite')).default;

  return {
    server: { host: '127.0.0.1', port: 1420, strictPort: true },
    plugins: [stripFontsourceWoffFallbacks(), react(), tailwind()],
    css: {
      postcss: {
        plugins: [{
          postcssPlugin: 'takt-type-sizes',
          OnceExit(styles: Root) {
            // Apply one point to app, Tailwind and BlockNote text in both webviews.
            const sizes = /^(?:font-size|--text-[a-z0-9]+|--level|--prev-level)$/;
            styles.walkDecls(sizes, (decl) => {
              const length = /^(\d*\.?\d+)(px|rem|em|%)$/.exec(decl.value);
              if (!length || Number(length[1]) === 0) { return; }

              // Parent-relative sizes already inherit their share of the increase.
              const [, amount, unit] = length;
              const inherited = unit === 'em' ? Number(amount) : unit === '%' ? Number(amount) / 100 : 0;
              if (inherited !== 1) {
                decl.value = `calc(${decl.value} + 1pt - ${inherited}pt)`;
              }
            });
          },
        }],
      },
    },
    resolve: {
      alias: viteAliases,
    },
    build: {
      rollupOptions: {
        input: ['index.html', 'quick-add.html'],
        output: {
          manualChunks: (id: string) => {
            if (!id.includes('/node_modules/')) {
              return undefined;
            }

            // Keep editor runtime dependencies isolated into stable cacheable chunks.
            if (id.includes('/node_modules/@blocknote/core/')) {
              return 'editor-bn-core';
            }
            if (id.includes('/node_modules/@blocknote/react/')) {
              return 'editor-bn-react';
            }
            if (id.includes('/node_modules/@blocknote/mantine/')) {
              return 'editor-bn-mantine';
            }
            if (id.includes('/node_modules/@blocknote/')) {
              return 'editor-bn-vendor';
            }
            if (id.includes('/node_modules/@tiptap/')) {
              return 'editor-tiptap';
            }
            if (id.includes('/node_modules/prosemirror-')) {
              return 'editor-prosemirror';
            }
            if (id.includes('/node_modules/@floating-ui/')) {
              return 'editor-floating';
            }
            if (
              id.includes('/node_modules/emoji-mart/')
              || id.includes('/node_modules/@emoji-mart/')
            ) {
              return 'editor-emoji';
            }

            return undefined;
          },
        },
      },
    },
  };
});
