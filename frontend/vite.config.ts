import fs from 'fs';
import path from 'path';
import { compile } from '@tailwindcss/node';
import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';

/**
 * Pure-JS Tailwind CSS v4 Vite plugin using `@tailwindcss/node` directly
 * (avoids native `@tailwindcss/oxide` scanner issues on Windows while preserving
 * full Tailwind v4 compilation, `@theme`, `@layer`, and HMR in dev/build).
 */
function tailwindNodePlugin(): Plugin {
  const rootDir = __dirname;

  function collectCandidates(): { files: string[]; candidates: Set<string> } {
    const files: string[] = [];
    const indexHtml = path.join(rootDir, 'index.html');
    if (fs.existsSync(indexHtml)) {
      files.push(indexHtml);
    }

    const walk = (dir: string) => {
      if (!fs.existsSync(dir)) return;
      for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        const fullPath = path.join(dir, entry.name);
        if (entry.isDirectory()) {
          walk(fullPath);
        } else if (/\.(tsx?|jsx?|html)$/.test(entry.name)) {
          files.push(fullPath);
        }
      }
    };

    walk(path.join(rootDir, 'src'));

    const candidates = new Set<string>();
    for (const file of files) {
      const content = fs.readFileSync(file, 'utf8');
      for (const token of content.split(/[\s"'`<>{}]+/)) {
        if (token && token.length <= 160) {
          candidates.add(token);
        }
      }
    }

    return { files, candidates };
  }

  return {
    name: 'practune-tailwind-v4-node',
    enforce: 'pre',
    async transform(code, id) {
      const cleanId = id.split('?')[0];
      if (!cleanId.endsWith('.css') || !code.includes('@import "tailwindcss"')) {
        return null;
      }

      const { files, candidates } = collectCandidates();
      for (const file of files) {
        this.addWatchFile(file);
      }

      const compiler = await compile(code, {
        base: path.dirname(cleanId),
        onDependency: (depPath) => {
          this.addWatchFile(depPath);
        },
      });

      return {
        code: compiler.build([...candidates]),
        map: null,
      };
    },
    handleHotUpdate({ file, server }) {
      if (/\.(tsx?|jsx?|html)$/.test(file)) {
        for (const mod of server.moduleGraph.idToModuleMap.values()) {
          if (mod.file && mod.file.endsWith('index.css')) {
            server.moduleGraph.invalidateModule(mod);
          }
        }
      }
    },
  };
}

// https://vite.dev/config/
export default defineConfig({
  plugins: [tailwindNodePlugin(), react()],
  server: {
    port: 5173,
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:8000',
        changeOrigin: true,
      },
      '/health': {
        target: 'http://127.0.0.1:8000',
        changeOrigin: true,
      },
    },
  },
});
