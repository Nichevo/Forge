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
    // The diagram frame's own script, beside the vendored Mermaid.
    files: ["build/diagram.js", "build/terminal-frame.js"],
    languageOptions: { ecmaVersion: 2023, sourceType: "script", globals: { ...globals.browser } },
  },
  {
    files: ["*.mjs", "test/**/*.mjs"],
    languageOptions: { globals: { ...globals.node } },
  },
];
