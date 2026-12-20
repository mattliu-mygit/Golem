// Serves the page with the fake host, opens routes in Chromium at a few window sizes, and fails
// when the page in the frame is taller or wider than the window: the app fills the window exactly,
// and only its own scrollers (the chat thread, the side panel) scroll. In a window narrower than
// the sidebar fits beside a tab (as Prompting Time's plugin pane often is), it also fails unless the
// sidebar folded to its rail and the open tab took the width; and wherever the chat's experiment
// panel is open, it fails when the panel scrolls sideways.
// Usage: npm run check:layout (needs Google Chrome installed; Playwright downloads no browser).
import { chromium } from "playwright";
import { createServer } from "vite";

const routes = ["/", "/hillclimbs/chat/chat-0think1", "/hillclimbs/chat/chat-judges5", "/hillclimbs/exp-0000run1", "/hillclimbs/exp-0000done", "/providers", "/settings"];
const sizes = [
  [1440, 900],
  [1440, 600],
  [1100, 900],
  [420, 800],
];
/** App.tsx's SIDEBAR_FITS_REM at 16px. */
const SIDEBAR_FITS = 48 * 16;
/**
 * How long the measurements must hold still before they count, and the longest a route may take
 * to settle. A change that comes later than SETTLED_MS after the last one goes unseen; nothing on
 * these routes waits on a timer to draw, so a route that gains one should wait for it here.
 */
const SETTLED_MS = 500;
const SETTLE_LIMIT_MS = 10_000;
// Port 0: the OS picks a free port, so two checkouts can run the check at once.
const server = await createServer({ server: { port: 0 }, logLevel: "error" });
await server.listen();
const { port } = server.httpServer.address();
const browser = await chromium.launch({ channel: "chrome" });
let failed = false;

const measure = (frame) =>
  frame.evaluate(() => {
    const panel = document.querySelector(".m-hc-panel:not([hidden])");
    return {
      tall: document.documentElement.scrollHeight,
      wide: document.documentElement.scrollWidth,
      main: document.querySelector(".m-main").getBoundingClientRect().width,
      panel: panel ? { scroll: panel.scrollWidth, client: panel.clientWidth } : null,
    };
  });

/** The route's measurements once they stop changing: charts settle a moment after the route draws. */
async function settled(frame) {
  const limit = Date.now() + SETTLE_LIMIT_MS;
  let seen = await measure(frame);
  let since = Date.now();
  while (Date.now() - since < SETTLED_MS && Date.now() < limit) {
    await new Promise((resolve) => setTimeout(resolve, 50));
    const now = await measure(frame);
    if (JSON.stringify(now) !== JSON.stringify(seen)) {
      seen = now;
      since = Date.now();
    }
  }
  return seen;
}

/** Checks every route at one window size, in a page of its own; returns its report lines. */
async function check([width, height]) {
  const lines = [];
  const page = await browser.newPage({ viewport: { width, height } });
  for (const route of routes) {
    await page.goto(`http://localhost:${port}/dev/?route=${encodeURIComponent(route)}`);
    const frame = await (await page.waitForSelector("iframe")).contentFrame();
    // The route has drawn when the page's main column has content.
    await frame.waitForSelector(".m-main *");
    const seen = await settled(frame);
    const at = `${route} at ${width}x${height}`;
    const problems = [];
    if (seen.tall > height) problems.push(`${at}: the page is ${seen.tall}px tall`);
    if (seen.wide > width) problems.push(`${at}: the page is ${seen.wide}px wide`);
    if (width < SIDEBAR_FITS && seen.main < width - 48) problems.push(`${at}: the open tab is ${Math.round(seen.main)}px wide; the sidebar should have folded`);
    if (seen.panel && seen.panel.scroll > seen.panel.client) problems.push(`${at}: the experiment panel's content is ${seen.panel.scroll}px wide in ${seen.panel.client}px`);
    if (problems.length) failed = true;
    lines.push(...(problems.length ? problems.map((problem) => `FAIL ${problem}`) : [`ok ${at}`]));
  }
  await page.close();
  return lines;
}

for (const lines of await Promise.all(sizes.map(check))) console.log(lines.join("\n"));
await browser.close();
await server.close();
process.exit(failed ? 1 : 0);
