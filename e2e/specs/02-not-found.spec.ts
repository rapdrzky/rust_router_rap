import { expect, test } from 'playwright/test';

test('unknown path renders the 404 page', async ({ page }) => {
  const response = await page.goto('/nope');
  expect(response?.status()).toBe(404);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('404');
  await expect(page.getByText('This path does not exist.')).toBeVisible();
});
