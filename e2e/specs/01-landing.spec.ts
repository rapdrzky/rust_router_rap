import { expect, test } from 'playwright/test';

test('landing page responds 200 with its hero heading', async ({ page }) => {
  const response = await page.goto('/');
  expect(response?.status()).toBe(200);
  await expect(page.getByRole('heading', { level: 1 })).toContainText('Faster Upstream');
});
