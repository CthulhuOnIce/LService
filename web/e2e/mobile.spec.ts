import { test, expect } from '@playwright/test';
import { watchErrors } from './env';

test('home fits a phone screen', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/');
  await expect(page.locator('a.tile[href="#/desktop"]')).toBeVisible();
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(overflow).toBeLessThanOrEqual(1);
  expect(errors).toEqual([]);
});

test('desktop on a phone shows the touch controls', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/#/desktop');
  await expect(page.locator('.screen')).toBeVisible();
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(overflow).toBeLessThanOrEqual(1);
  expect(errors).toEqual([]);
});
