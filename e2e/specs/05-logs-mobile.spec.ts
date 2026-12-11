import { expect, test } from 'playwright/test';

test.use({ viewport: { width: 390, height: 844 } });

test('logs page fits a phone viewport and shows the empty state', async ({ page }) => {
  await page.goto('/logs');
  await expect(page.getByText('No requests in this period.')).toBeVisible();

  const widths = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    clientWidth: document.documentElement.clientWidth,
  }));
  expect(widths.scrollWidth).toBeLessThanOrEqual(widths.clientWidth + 1);
});
