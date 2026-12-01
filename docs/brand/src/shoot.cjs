// Chrome helper for the brand sources. See README.md in this folder.
//   node shoot.cjs elements <page.html> <out dir>   screenshots every <body> child that has an id, with transparency
//   node shoot.cjs pdf <guide.html> <guide.pdf>     reports pages whose content overflows, then writes the PDF
// PLAYWRIGHT_PATH may point at a playwright install; CHROME_PATH at a Chrome or Edge binary.
const { chromium } = require(process.env.PLAYWRIGHT_PATH || "playwright");
const url = require("url"), path = require("path"), fs = require("fs");

(async () => {
  const [mode, input, output] = process.argv.slice(2);
  if (!["elements", "pdf"].includes(mode) || !input || !output) throw new Error("usage: shoot.cjs elements|pdf <input.html> <output>");
  const browser = await chromium.launch(process.env.CHROME_PATH ? { executablePath: process.env.CHROME_PATH } : {});
  const pg = await browser.newPage({ viewport: { width: 1200, height: 1100 }, deviceScaleFactor: 1 });
  await pg.goto(url.pathToFileURL(path.resolve(input)).href);

  if (mode === "elements") {
    fs.mkdirSync(output, { recursive: true });
    for (const id of await pg.locator("body > [id]").evaluateAll(els => els.map(e => e.id)))
      await pg.locator("#" + id).screenshot({ path: path.join(output, id + ".png"), omitBackground: true });
  } else {
    await pg.emulateMedia({ media: "print" });
    await pg.evaluate(() => document.fonts.ready);
    const report = await pg.locator("section.page").evaluateAll(els => els.map((el, i) => {
      const main = el.querySelector("main");
      if (!main) return null;
      const box = main.getBoundingClientRect();
      let used = 0;
      for (const c of main.children) used = Math.max(used, c.getBoundingClientRect().bottom - box.top);
      return { page: i + 1, name: el.getAttribute("aria-label"), free: Math.round(box.height - used) };
    }));
    const over = report.filter(r => r && r.free < 0);
    for (const r of over) console.log(`page ${r.page} (${r.name}) overflows by ${-r.free} px`);
    await pg.pdf({ path: output, printBackground: true, preferCSSPageSize: true, tagged: true, outline: true });
    console.log(`${report.length} pages, ${over.length} overflowing`);
    if (over.length) process.exitCode = 2;
  }
  await browser.close();
})().catch(e => { console.error(e); process.exitCode = 1; });
