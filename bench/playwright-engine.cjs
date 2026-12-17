// JSON lines adapter for the Chromium baseline. One isolated browser per run.
const { chromium } = require('playwright-core');
const lines = require('node:readline').createInterface({ input: process.stdin });
async function main() {
  const browser = await chromium.launch({
    executablePath: process.env.MAR_CHROMIUM,
    chromiumSandbox: true,
    headless: true,
  });
  const page = await browser.newPage({ locale: 'en-US', viewport: { width: 1280, height: 800 } });
  page.setDefaultTimeout(10000);
  console.log(JSON.stringify({ version: browser.version() }));
  try {
    for await (const line of lines) {
      const { op, url, ref, text } = JSON.parse(line);
      try {
        let result;
        if (op === 'open') {
          const response = await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 20000 });
          result = { title: await page.title(), url: page.url(), status: response?.status() };
        } else if (op === 'snapshot') result = { text: await page.ariaSnapshot({ mode: 'ai' }) };
        else if (op === 'extract') result = { text: await page.locator('body').innerText() };
        else if (op === 'click' || op === 'fill') {
          if (!/^(f\d+)?e\d+$/.test(ref)) throw Error('invalid ref');
          const locator = page.locator('aria-ref=' + ref);
          if (op === 'click') await locator.click();
          else await locator.fill(text);
          result = { url: page.url(), title: await page.title() };
        } else throw Error('unsupported command');
        console.log(JSON.stringify(result));
      } catch (e) {
        console.log(JSON.stringify({ error: e.message.slice(0, 200) }));
      }
    }
  } finally {
    await browser.close();
  }
}
main().catch((e) => {
  console.error(e.message);
  process.exitCode = 1;
});
