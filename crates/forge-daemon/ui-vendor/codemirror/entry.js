// What the Code page uses from CodeMirror 6, as one global `ForgeCM`.
// Built into src/ui/vendor/codemirror/codemirror.js by build.mjs.
import { EditorState, Compartment, Prec, StateField, StateEffect } from "@codemirror/state";
import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection, dropCursor,
  rectangularSelection, crosshairCursor, highlightSpecialChars, Decoration, ViewPlugin, WidgetType, GutterMarker, gutter } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab, toggleComment, undo, redo } from "@codemirror/commands";
import { syntaxHighlighting, HighlightStyle, indentOnInput, bracketMatching, foldGutter, foldKeymap, indentUnit, StreamLanguage, LanguageSupport } from "@codemirror/language";
import { searchKeymap, highlightSelectionMatches, openSearchPanel } from "@codemirror/search";
import { autocompletion, completionKeymap, closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import { lintKeymap, lintGutter, setDiagnostics, forEachDiagnostic } from "@codemirror/lint";
import { tags } from "@lezer/highlight";
import { LSPClient, languageServerExtensions, formatDocument, renameSymbol, jumpToDefinition, findReferences } from "@codemirror/lsp-client";
import { python } from "@codemirror/lang-python";
import { rust } from "@codemirror/lang-rust";
import { javascript } from "@codemirror/lang-javascript";
import { json } from "@codemirror/lang-json";
import { markdown } from "@codemirror/lang-markdown";
import { html } from "@codemirror/lang-html";
import { css } from "@codemirror/lang-css";
import { cpp } from "@codemirror/lang-cpp";
import { sql } from "@codemirror/lang-sql";
import { yaml } from "@codemirror/lang-yaml";
import { toml } from "@codemirror/legacy-modes/mode/toml";
import { shell } from "@codemirror/legacy-modes/mode/shell";
import { powerShell } from "@codemirror/legacy-modes/mode/powershell";
import { go } from "@codemirror/legacy-modes/mode/go";
import { dockerFile } from "@codemirror/legacy-modes/mode/dockerfile";
import { lua } from "@codemirror/legacy-modes/mode/lua";
import { properties } from "@codemirror/legacy-modes/mode/properties";
import { diff } from "@codemirror/legacy-modes/mode/diff";

const legacy = (mode) => () => new LanguageSupport(StreamLanguage.define(mode));

// Language by file name ending; `id` is the LSP language id.
const LANGS = {
  py: ["python", python], pyw: ["python", python], pyi: ["python", python],
  rs: ["rust", rust],
  js: ["javascript", javascript], mjs: ["javascript", javascript], cjs: ["javascript", javascript],
  ts: ["typescript", () => javascript({ typescript: true })], tsx: ["typescriptreact", () => javascript({ typescript: true, jsx: true })], jsx: ["javascriptreact", () => javascript({ jsx: true })],
  json: ["json", json], md: ["markdown", markdown], markdown: ["markdown", markdown],
  html: ["html", html], htm: ["html", html], css: ["css", css],
  c: ["c", cpp], h: ["c", cpp], cpp: ["cpp", cpp], cc: ["cpp", cpp], hpp: ["cpp", cpp],
  sql: ["sql", sql], yaml: ["yaml", yaml], yml: ["yaml", yaml],
  toml: ["toml", legacy(toml)], sh: ["shellscript", legacy(shell)], bash: ["shellscript", legacy(shell)],
  ps1: ["powershell", legacy(powerShell)], go: ["go", legacy(go)], lua: ["lua", legacy(lua)],
  ini: ["ini", legacy(properties)], cfg: ["ini", legacy(properties)], env: ["ini", legacy(properties)],
  diff: ["diff", legacy(diff)], patch: ["diff", legacy(diff)],
};
function languageFor(name) {
  const lower = String(name || "").toLowerCase();
  const base = lower.split(/[\\/]/).pop();
  if (base === "dockerfile") return { id: "dockerfile", ext: legacy(dockerFile)() };
  const dot = base.lastIndexOf(".");
  const hit = dot >= 0 ? LANGS[base.slice(dot + 1)] : null;
  return hit ? { id: hit[0], ext: hit[1]() } : { id: "plaintext", ext: [] };
}

window.ForgeCM = {
  EditorState, Compartment, Prec, StateField, StateEffect, EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection, dropCursor,
  rectangularSelection, crosshairCursor, highlightSpecialChars, Decoration, ViewPlugin, WidgetType, GutterMarker, gutter,
  defaultKeymap, history, historyKeymap, indentWithTab, toggleComment, undo, redo,
  syntaxHighlighting, HighlightStyle, indentOnInput, bracketMatching, foldGutter, foldKeymap, indentUnit,
  searchKeymap, highlightSelectionMatches, openSearchPanel,
  autocompletion, completionKeymap, closeBrackets, closeBracketsKeymap,
  lintKeymap, lintGutter, setDiagnostics, forEachDiagnostic, tags,
  LSPClient, languageServerExtensions, formatDocument, renameSymbol, jumpToDefinition, findReferences,
  languageFor,
};
