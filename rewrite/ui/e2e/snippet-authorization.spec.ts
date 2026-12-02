import { expect, test } from '@playwright/test';

for (const provider of ['GitHub', 'Gitee']) {
  test(`${provider} browser authorization cancels without binding and saves an approved account`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
    await page.goto('/settings?fixture=snippetAuthorization');
    await page.getByRole('link', { name: new RegExp(`^${provider}`) }).click();
    const start = page.getByRole('button', { name: '在浏览器授权' });
    await start.click();
    const sheet = page.getByRole('dialog', { name: '浏览器授权' });
    await expect(sheet).toBeVisible();
    if (provider === 'GitHub') {
      await expect(sheet.getByText('TEST-1234', { exact: true })).toBeVisible();
    }
    await page.keyboard.press('Escape');
    await expect(sheet).toHaveCount(0);
    await expect(page.locator('html')).toHaveAttribute('data-snippet-authorization-cancelled', '1');
    await expect(page.getByText('已连接 browser-fixture-account')).toHaveCount(0);
    await start.click();
    await sheet.getByRole('button', { name: '打开浏览器' }).click();
    await expect(page.getByText('已连接 browser-fixture-account')).toBeVisible();
  });
}

test('expired browser authorization returns to a usable token form', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings?fixture=snippetAuthorizationExpired');
  await page.getByRole('link', { name: /^GitHub/ }).click();
  await page.getByRole('button', { name: '在浏览器授权' }).click();
  await page.getByRole('button', { name: '打开浏览器' }).click();
  await expect(page.getByRole('alert')).toContainText('授权已过期');
  await expect(page.getByLabel('个人访问令牌')).toBeEnabled();
});
