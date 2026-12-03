import js from "@eslint/js";
import globals from "globals";

export default [
  js.configs.recommended,
  {
    files: ["build/app.js"],
    languageOptions: {
      ecmaVersion: 2023,
      sourceType: "script",
      // The window keeps its own `status` (the service's last answer),
      // not the browser's old window.status.
      globals: { ...globals.browser, status: "off" },
    },
    rules: {
      "no-unused-vars": ["error", { args: "none", caughtErrors: "none" }],
    },
  },
  {
    files: ["*.mjs", "test/**/*.mjs"],
    languageOptions: { globals: { ...globals.node } },
  },
];
