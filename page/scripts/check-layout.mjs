// Serves the page with the fake host, opens routes in Chromium at a few window heights, and fails
// when the page in the frame is taller than the window: the app fills the window exactly, and only
// its own scrollers (the chat thread, the side panel) scroll.
// Usage: npm run check:layout (needs Google Chrome installed; Playwright downloads no browser).
import { chromium } from "playwright";
import { createServer } from "vite";

const port = 5196;
const routes = ["/", "/hillclimbs/chat/chat-0think1", "/hillclimbs/chat/chat-judges5", "/hillclimbs/exp-0000run1", "/providers", "/settings"];
const heights = [900, 600];
const server = await createServer({ server: { port, strictPort: true }, logLevel: "error" });
await server.listen();
const browser = await chromium.launch({ channel: "chrome" });
let failed = false;
for (const height of heights) {
  const page = await browser.newPage({ viewport: { width: 1440, height } });
  for (const route of routes) {
    await page.goto(`http://localhost:${port}/dev/?route=${encodeURIComponent(route)}`);
    const frame = await (await page.waitForSelector("iframe")).contentFrame();
    // The route has drawn when the page's main column has content; charts settle a moment later.
    await frame.waitForSelector(".m-main *");
    await page.waitForTimeout(1000);
    const { scroll, window } = await frame.evaluate(() => ({ scroll: document.documentElement.scrollHeight, window: innerHeight }));
    if (scroll > window) {
      failed = true;
      console.log(`FAIL ${route} at ${height}px: the page is ${scroll}px tall in a ${window}px window`);
    } else console.log(`ok ${route} at ${height}px: the page fits the window`);
  }
  await page.close();
}
await browser.close();
await server.close();
process.exit(failed ? 1 : 0);
