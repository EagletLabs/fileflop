// start.js's right-click paste and update notice, with a made-up page around it: `node --test crates/web/tests/`.
// (No browser: what a browser does with a click or the clipboard still has to be seen in one.)
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const source = readFileSync(new URL("../static/start.js", import.meta.url), "utf8")
  .replaceAll("import.meta.url", "PAGE").replaceAll("await import(", "await load(");

class Element {
  constructor() { this.listeners = {}; this.style = {}; this.children = []; this.attributes = {}; }
  addEventListener(kind, run) { (this.listeners[kind] ||= []).push(run); }
  setAttribute(name, value) { this.attributes[name] = value; }
  append(...more) { for (const one of more) { this.children.push(one); if (one instanceof Element) one.parent = this; } }
  remove() { this.parent.children.splice(this.parent.children.indexOf(this), 1); this.parent = undefined; }
  contains(other) { return other === this || this.children.some((one) => one.contains?.(other)); }
  focus() {}
  fire(kind, event = {}) { for (const run of this.listeners[kind] || []) run(event); }
}

async function page({ platform = "Linux x86_64", clipboard, permission } = {}) {
  const canvas = new Element(), body = new Element(), window = new Element(), said = [];
  const state = { mark: "?v=aa", unsaved: false, reloads: 0, now: 100000, timers: [] };
  const document = Object.assign(new Element(), {
    body, hidden: false, documentElement: { lang: "en" },
    getElementById: (id) => (id === "fileflop" ? canvas : new Element()),
    createElement: () => new Element(),
  });
  class Handle {
    async start() {}
    pad_click() { return { free() {} }; }
    pad_paste(_, text) { said.push(["paste", text]); }
    pad_trouble(why) { said.push(["trouble", why]); }
    pad_unsaved() { return state.unsaved; }
    panic_message() {}
  }
  const load = async () => ({ default: async () => {}, WebHandle: Handle, PasteTrouble: { Waiting: 0, Blocked: 1, Unavailable: 2 } });
  const navigator = { platform, clipboard, permissions: permission && { query: async () => ({ state: permission }) } };
  const given = {
    PAGE: "https://files.example.com/start.js?v=aa", load, window, document, navigator,
    location: { reload: () => state.reloads++ },
    fetch: async () => ({ ok: true, text: async () => `<script src="/start.js${state.mark}"></script>` }),
    Date: { now: () => state.now },
    // Time only moves when a test waits; what is asked "now and then" is never run.
    setTimeout: (run, ms) => setImmediate(() => { state.now += ms; run(); }),
    clearTimeout: clearImmediate, setInterval: () => {},
  };
  const AsyncFunction = (async () => {}).constructor;
  await new AsyncFunction(...Object.keys(given), source)(...Object.values(given));
  const settle = async (turns = 200) => { for (let i = 0; i < turns; i++) await new Promise(setImmediate); };
  const menu = async (more = {}) => {
    const event = { isTrusted: true, button: 2, prevented: false, preventDefault() { this.prevented = true; }, stopImmediatePropagation() {}, ...more };
    canvas.fire("contextmenu", event);
    await settle(5);
    return event;
  };
  const look = async (mark) => { state.mark = mark; state.now += 60000; window.fire("focus"); await settle(5); };
  return { canvas, body, said, state, menu, look, settle };
}

const reads = (answer) => ({ calls: 0, readText() { this.calls++; return answer(); } });

test("the clipboard is read at the menu event, and nowhere else", async () => {
  const clipboard = reads(async () => "text");
  const p = await page({ clipboard });
  assert.deepEqual(Object.keys(p.canvas.listeners), ["contextmenu"]);
  assert.equal((await p.menu()).prevented, true);
  assert.deepEqual(p.said, [["paste", "text"]]);
});

test("a refused read and an empty one are told apart", async () => {
  const refused = await page({ clipboard: reads(async () => { throw new Error("no"); }) });
  await refused.menu();
  assert.deepEqual(refused.said, [["paste", undefined]]);
  const empty = await page({ clipboard: reads(async () => "") });
  await empty.menu();
  assert.deepEqual(empty.said, [["paste", ""]]);
});

test("Shift, a blocked and a missing clipboard leave the browser's menu", async () => {
  const clipboard = reads(async () => "text");
  const shift = await page({ clipboard });
  assert.equal((await shift.menu({ shiftKey: true })).prevented, false);
  assert.deepEqual(shift.said, []);
  const blocked = await page({ clipboard, permission: "denied" });
  assert.equal((await blocked.menu()).prevented, false);
  assert.deepEqual(blocked.said, [["trouble", 1]]);
  const none = await page();
  assert.equal((await none.menu()).prevented, false);
  assert.deepEqual(none.said, [["trouble", 2]]);
  assert.equal(clipboard.calls, 0);
});

test("on a Mac, Ctrl + click pastes nothing", async () => {
  const clipboard = reads(async () => "text");
  const p = await page({ platform: "MacIntel", clipboard });
  await p.menu({ button: 0, ctrlKey: true });
  await p.menu({ button: 2, ctrlKey: true });
  assert.equal(clipboard.calls, 0);
  await p.menu();
  assert.equal(clipboard.calls, 1);
});

test("the notice: put away for one update, back for the next", async () => {
  const p = await page();
  await p.look("?v=aa");
  assert.equal(p.body.children.length, 0);
  await p.look("?v=bb");
  const [bar] = p.body.children;
  let kept = false;
  bar.fire("mousedown", { preventDefault: () => { kept = true; } });
  assert.ok(kept, "the keyboard stays in the pad");
  bar.children[1].children[1].onclick();
  await p.look("?v=bb");
  assert.equal(p.body.children.length, 0);
  await p.look("?v=cc");
  assert.equal(p.body.children.length, 1);
});

test("Reload waits for what is typed, and says so when it can't be saved", async () => {
  const p = await page();
  await p.look("?v=bb");
  const [said, { children: [button] }] = p.body.children[0].children;
  p.state.unsaved = true;
  button.onclick();
  await p.settle(20);
  assert.equal(p.state.reloads, 0);
  p.state.unsaved = false;
  await p.settle();
  assert.equal(p.state.reloads, 1);
  p.state.unsaved = true;
  await button.onclick();
  assert.equal(p.state.reloads, 1);
  assert.equal(said.textContent, "What you typed isn't saved yet.");
  await button.onclick();
  assert.equal(p.state.reloads, 2, "the next press reloads anyway");
});
