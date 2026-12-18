// Serves the page with the fake host, opens routes in Chromium at a few window sizes, and fails
// when the page in the frame is taller or wider than the window: the app fills the window exactly,
// and only its own scrollers (the chat thread, the side panel) scroll. In a window narrower than
// the sidebar fits beside a tab (as Prompting Time's plugin pane often is), it also fails unless the
// sidebar folded to its rail and the open tab took the width; and wherever the chat's experiment
// panel is open, it fails when the panel scrolls sideways.
// Usage: npm run check:layout (needs Google Chrome installed; Playwright downloads no browser).
import { chromium } from "playwright";
import { createServer } from "vite";

const port = 5196;
const routes = ["/", "/hillclimbs/chat/chat-0think1", "/hillclimbs/chat/chat-judges5", "/hillclimbs/exp-0000run1", "/hillclimbs/exp-0000done", "/providers", "/settings"];
const sizes = [
  [1440, 900],
  [1440, 600],
  [1100, 900],
  [420, 800],
];
/** App.tsx's SIDEBAR_FITS_REM at 16px. */
const SIDEBAR_FITS = 48 * 16;
const server = await createServer({ server: { port, strictPort: true }, logLevel: "error" });
await server.listen();
const browser = await chromium.launch({ channel: "chrome" });
let failed = false;
const fail = (message) => {
  failed = true;
  console.log(`FAIL ${message}`);
};
for (const [width, height] of sizes) {
  const page = await browser.newPage({ viewport: { width, height } });
  for (const route of routes) {
    await page.goto(`http://localhost:${port}/dev/?route=${encodeURIComponent(route)}`);
    const frame = await (await page.waitForSelector("iframe")).contentFrame();
    // The route has drawn when the page's main column has content; charts settle a moment later.
    await frame.waitForSelector(".m-main *");
    await page.waitForTimeout(1000);
    const at = `${route} at ${width}x${height}`;
    const seen = await frame.evaluate(() => {
      const panel = document.querySelector(".m-hc-panel:not([hidden])");
      return {
        tall: document.documentElement.scrollHeight,
        wide: document.documentElement.scrollWidth,
        main: document.querySelector(".m-main").getBoundingClientRect().width,
        panel: panel ? { scroll: panel.scrollWidth, client: panel.clientWidth } : null,
      };
    });
    const before = failed;
    if (seen.tall > height) fail(`${at}: the page is ${seen.tall}px tall`);
    if (seen.wide > width) fail(`${at}: the page is ${seen.wide}px wide`);
    if (width < SIDEBAR_FITS && seen.main < width - 48) fail(`${at}: the open tab is ${Math.round(seen.main)}px wide; the sidebar should have folded`);
    if (seen.panel && seen.panel.scroll > seen.panel.client) fail(`${at}: the experiment panel's content is ${seen.panel.scroll}px wide in ${seen.panel.client}px`);
    if (failed === before) console.log(`ok ${at}`);
  }
  await page.close();
}
await browser.close();
await server.close();
process.exit(failed ? 1 : 0);
