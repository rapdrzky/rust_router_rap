import { expect, type Page } from 'playwright/test';

export const OWNER_PASSWORD = process.env.E2E_OWNER_PASSWORD || 'e2e-owner-password';

/** Sign in through the real owner form; leaves the browser on /overview. */
export async function signInOwner(page: Page): Promise<void> {
  await page.goto('/signin');
  await page.getByRole('button', { name: 'Sign In for Owner Only' }).click();
  await page.locator('input[name="password"]').fill(OWNER_PASSWORD);
  await Promise.all([
    page.waitForURL('**/overview'),
    page.getByRole('button', { name: 'Sign In', exact: true }).click(),
  ]);
  await expect(page.getByRole('heading', { name: 'Traffic overview' })).toBeVisible();
}
