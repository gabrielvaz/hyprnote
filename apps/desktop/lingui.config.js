import { defineConfig } from "@lingui/cli";

export default defineConfig({
  sourceLocale: "en",
  locales: ["ko", "en", "pt-BR"],
  catalogs: [
    {
      path: "<rootDir>/src/locales/{locale}/messages",
      include: ["<rootDir>/src", "../../packages/utils/src"],
      exclude: ["**/node_modules/**"],
    },
  ],
});
