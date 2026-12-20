// Render the real desktop UI with two example computers. No live Tauri IPC or server.
const { chromium } = require(process.env.PLAYWRIGHT_PATH || "playwright");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "../../..");
const ui = path.join(root, "desktop/ui");
const fixtures = path.join(root, "fixtures/ipc");
const events = Object.fromEntries(fs.readdirSync(fixtures)
  .filter(file => file.endsWith(".json"))
  .map(file => [file.slice(0, -5), require(path.join(fixtures, file))]));

const state = events.app_state;
const [pc] = state.peers;
pc.monitors = pc.monitors.slice(0, 1);
pc.their_perms.control = true;
pc.caps.push("clip_mesh");
pc.name = "Studio PC";
state.me.name = state.settings.name = "MacBook Pro";
state.settings.receive_dir = "/Users/demo/Downloads";
state.os_permissions.accessibility = "granted";
state.os_permissions.listen_events = "granted";
state.layout.doc.devices[1].monitors = state.layout.doc.devices[1].monitors.slice(0, 1);
for (const device of state.layout.detected) device.monitors = device.monitors.slice(0, 1);
Object.assign(state.layout.doc, { unplaced: [], unplaced_monitors: [] });
state.layout.conflicts = [];
Object.assign(state, {
  peers: [pc], roster: [], controlled_by: null, pointer_on: null, transfers: [], candidates: [],
  pairing: { open_until: null, attempts_left: 3, closed_reason: null },
  focus: { mode: "remote", peer: pc.id },
});
events.settings = state.settings;

const entry = `import * as ipc from "./lib/ipc.js";
  import { toFake } from "./lib/fixtures.js";
  const events = ${JSON.stringify(events)};
  ipc.useFake(toFake({ state: events.app_state, events }));
  await import("./app.js");`;

async function capture(browser, colorScheme) {
  const page = await browser.newPage({
    // The example controller is a Mac even when screenshots run on Windows or Linux.
    userAgent: "Tetituts workspace fixture (macOS)",
    colorScheme, viewport: { width: 1040, height: 660 }, deviceScaleFactor: 1.5,
    reducedMotion: "reduce", locale: "en-US",
  });
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin !== "https://fixture.invalid") return route.abort();
    if (url.pathname === "/frame.html") return route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><style>
        body { margin: 0; padding: 20px; border-radius: 22px; background: linear-gradient(125deg, #ead7c9, #f1ece5 54%, #c0cfd5); }
        @media (prefers-color-scheme: dark) { body { background: linear-gradient(125deg, #695144, #473e38 54%, #344e5d); } }
        iframe { display: block; border: none; border-radius: 12px; box-shadow: 0 3px 12px #1c14112e; }
      </style><iframe width="1000" height="620" src="/index.html"></iframe>`,
    });
    if (url.pathname === "/fixture.js")
      return route.fulfill({ contentType: "text/javascript", body: entry });
    const file = path.join(ui, url.pathname);
    if (url.pathname === "/index.html")
      return route.fulfill({ contentType: "text/html", body: fs.readFileSync(file, "utf8")
        .replace('src="app.js"', 'src="fixture.js"') });
    return route.fulfill({ path: file });
  });
  await page.goto("https://fixture.invalid/frame.html");
  const app = page.frameLocator("iframe");
  await app.locator(".home-screen[data-receiving=true]").waitFor();
  await app.getByText("Ctrl + Option + Shift + Esc", { exact: true }).waitFor();
  await app.locator("[data-panel=home]").getByText("Both ways · MacBook Pro ↔ Studio PC", { exact: true }).waitFor();
  await app.locator("body").evaluate(() => document.fonts.ready);
  await page.screenshot({
    path: path.resolve(__dirname, "..", `workspace-${colorScheme}.png`),
    animations: "disabled", omitBackground: true,
  });
  await page.close();
}

(async () => {
  const browser = await chromium.launch(process.env.CHROME_PATH ? { executablePath: process.env.CHROME_PATH } : {});
  try {
    await capture(browser, "light");
    await capture(browser, "dark");
  } finally {
    await browser.close();
  }
})().catch(error => { console.error(error); process.exitCode = 1; });
