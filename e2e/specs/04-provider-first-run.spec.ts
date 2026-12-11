import { expect, test } from 'playwright/test';
import { signInOwner } from './helpers';

test('adding a provider marks step 1 done on the overview', async ({ page }) => {
  await signInOwner(page);

  await page.goto('/providers');
  await expect(page.getByText('No providers configured')).toBeVisible();
  await page.getByRole('button', { name: 'Add provider' }).click();

  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await dialog.getByLabel('Name').fill('e2e-upstream');
  await dialog.getByRole('button', { name: 'Add provider' }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByText('e2e-upstream')).toBeVisible();

  await page.goto('/overview');
  const step = page.locator('li.ov-firstrun-step').filter({ hasText: 'Add a provider' });
  await expect(step.getByText('Done', { exact: true })).toBeVisible();
});
