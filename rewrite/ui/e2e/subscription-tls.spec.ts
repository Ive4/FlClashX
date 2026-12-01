import { expect, test } from '@playwright/test';

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
});

test('uses explicit subscription TLS preferences and keeps the certificate warning visible', async ({ page }) => {
  await page.goto('/settings/connection?fixture=connected');
  const verify = page.getByRole('switch', { name: '校验订阅服务器 TLS 证书' });
  await expect(verify).toBeChecked();
  await expect(verify).toHaveAccessibleDescription(/订阅下载会接受不可信证书/);
  await verify.click();
  await expect(verify).not.toBeChecked();
  await verify.click();
  await expect(verify).toBeChecked();
});

test('keeps the strict state when the host refuses a TLS preference write', async ({ page }) => {
  await page.goto('/settings/connection?fixture=uiErrors');
  const verify = page.getByRole('switch', { name: '校验订阅服务器 TLS 证书' });
  await expect(verify).toBeChecked();
  await verify.click();
  await expect(page.getByRole('alert').filter({ hasText: /版本|已更新|重试/ })).toBeVisible();
  await expect(verify).toBeChecked();
});
