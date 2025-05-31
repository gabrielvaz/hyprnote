import type { Config } from "tailwindcss";
// Assuming uiTailwindConfig is exported as default from packages/ui/tailwind.config.ts
// Adjust path if necessary, this needs to work in Node.js context for Tailwind CLI
import uiTailwindConfig from "../../packages/ui/tailwind.config";

const config = {
  // Use the uiTailwindConfig as a preset
  presets: [uiTailwindConfig],
  content: [
    "./src/**/*.{js,ts,jsx,tsx}", // Desktop app's own files
    "./index.html",
    // Add path to @hypr/ui components so Tailwind can scan them for utility classes
    // This path is relative to apps/desktop/tailwind.config.ts
    "../../packages/ui/src/components/**/*.{ts,tsx}",
    "../../packages/ui/src/styles/**/*.css",
  ],
  theme: {
    extend: {
      // Desktop-specific extensions can go here
      fontFamily: {
        "racing-sans": ["Racing Sans One", "cursive"],
      },
    },
  },
  // Plugins from uiTailwindConfig should be inherited if it's a preset.
  // If not, or if you need desktop-specific plugins:
  plugins: [],
} satisfies Config;

export default config;
