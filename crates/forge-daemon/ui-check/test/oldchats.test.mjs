import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { chatsByProject, importSummary, chatSourceName } = load(["chatsByProject", "importSummary", "chatSourceName"]);

test("old chats group by project with Not sorted yet first", () => {
  const g = chatsByProject([{ id: 1, project: "web" }, { id: 2, project: "inbox" }, { id: 3, project: "app" }, { id: 4, project: "web" }]);
  assert.equal(JSON.stringify(g.map(([n, c]) => [n, c.map((x) => x.id)])), '[["inbox",[2]],["app",[3]],["web",[1,4]]]');
});

test("a bring-in says what it did", () => {
  assert.equal(importSummary({ found: 0 }), "No chats found in that.");
  assert.equal(importSummary({ found: 5, added: 3, sorted: 1, already: 2 }), "5 chats found: 3 brought in, 1 sorted into projects, 2 already here.");
  assert.equal(importSummary({ found: 2, added: 0, sorted: 0, already: 2 }), "2 chats found: 0 brought in, 2 already here.");
});

test("sources read as app names", () => {
  assert.equal(chatSourceName("chatgpt"), "ChatGPT");
  assert.equal(chatSourceName("openwebui"), "Open WebUI");
  assert.equal(chatSourceName("other"), "other");
});
