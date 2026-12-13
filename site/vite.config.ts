import tailwindcss from "@tailwindcss/vite";
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
import viteReact from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// Static site: the one route is prerendered into out/, no server at runtime.
export default defineConfig({
  plugins: [
    tailwindcss(),
    tanstackStart({
      pages: [{ path: "/" }],
      prerender: { enabled: true, crawlLinks: false, failOnError: true },
    }),
    viteReact(),
  ],
  // src/readme.ts imports ../README.md, one level above the Vite root.
  server: { fs: { allow: [".."] } },
  environments: {
    client: { build: { outDir: "out" } },
    ssr: { build: { outDir: ".tanstack/server" } },
  },
});
