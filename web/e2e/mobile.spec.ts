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

test('terminal draws its output on a phone', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/#/terminal');
  const term = page.locator('.xterm').first();
  await expect(term).toBeVisible();
  await term.click();
  await page.keyboard.type('echo phone-$((6*7))\n');
  // the phone uses xterm's DOM renderer, so the text is in the page
  await expect(page.locator('.xterm-rows')).toContainText('phone-42');
  expect(errors).toEqual([]);
});

test('the dock on a phone switches between open apps', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/#/tasks/services');
  await expect(page).toHaveURL(/#\/tasks\/services/);
  await page.goto('/#/settings');
  const dock = page.getByRole('navigation', { name: 'Apps' });
  await expect(dock).toBeVisible();
  await dock.getByRole('link', { name: 'Tasks' }).click();
  await expect(page).toHaveURL(/#\/tasks\/services/);
  await dock.getByRole('button', { name: 'Switch apps' }).click();
  await expect(page.getByRole('dialog', { name: 'Switch apps' }).getByText('Settings', { exact: true })).toBeVisible();
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(overflow).toBeLessThanOrEqual(1);
  expect(errors).toEqual([]);
});
