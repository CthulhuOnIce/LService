import { test, expect } from '@playwright/test';
import { watchErrors, env, api } from './env';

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

test('terminal extra keys: a sticky Ctrl applies to the next key', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/#/terminal');
  const term = page.locator('.xterm').first();
  await expect(term).toBeVisible();
  await term.click();
  await page.keyboard.type('echo wrong');
  // Ctrl then u: the shell clears the line
  const bar = page.getByRole('toolbar', { name: 'Extra keys' });
  await bar.getByRole('button', { name: 'Ctrl' }).click();
  await page.keyboard.type('u');
  await page.keyboard.type('echo right-$((20+22))\n');
  await expect(page.locator('.xterm-rows')).toContainText('right-42');
  await expect(page.locator('.xterm-rows')).not.toContainText('wrongecho');
  await expect(bar.getByRole('button', { name: 'Ctrl' })).not.toHaveClass(/on/);
  expect(errors).toEqual([]);
});

test('editor key row moves the cursor and selects on a phone', async ({ page }) => {
  const errors = watchErrors(page);
  const { work } = env();
  await page.goto('/');
  expect((await api(page, 'POST', '/api/fs/newfile', { path: work + '/phone.txt' })).status).toBeLessThan(300);
  await page.goto('/#/editor?path=' + encodeURIComponent(work + '/phone.txt'));
  const cm = page.locator('.cm-content');
  await expect(cm).toBeVisible();
  await cm.click();
  await page.keyboard.type('abc');
  const row = page.getByRole('toolbar', { name: 'Editing keys' });
  await row.getByRole('button', { name: 'Select' }).click();
  await row.getByRole('button', { name: 'Left' }).click();
  await row.getByRole('button', { name: 'Left' }).click();
  await page.keyboard.type('X');
  await expect(cm).toHaveText('aX');
  expect(errors).toEqual([]);
});

test('the extra-keys layout is set in Settings', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/#/settings/keys');
  const term = page.getByRole('group', { name: 'Terminal keys to show' });
  await term.getByRole('button', { name: 'PgUp' }).click();
  await page.getByRole('textbox', { name: 'Terminal characters' }).fill('^C zz');
  await page.goto('/#/terminal');
  await expect(page.locator('.xterm').first()).toBeVisible();
  const bar = page.getByRole('toolbar', { name: 'Extra keys' });
  await expect(bar.getByRole('button', { name: 'zz' })).toBeVisible();
  await expect(bar.getByRole('button', { name: '^C' })).toBeVisible();
  await expect(bar.getByRole('button', { name: 'PageUp' })).toHaveCount(0);
  await expect(bar.getByRole('button', { name: '|' })).toHaveCount(0);
  await page.evaluate(() => localStorage.removeItem('ls.keybar'));
  expect(errors).toEqual([]);
});
