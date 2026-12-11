import { expect, test } from 'playwright/test';
import { signInOwner } from './helpers';

test('owner signs in with the configured password', async ({ page }) => {
  await signInOwner(page);
  await expect(page.getByText('First run', { exact: true })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Route your first request' })).toBeVisible();
});
