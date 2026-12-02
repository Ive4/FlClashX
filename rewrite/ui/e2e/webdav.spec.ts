import { expect, test } from '@playwright/test';

test('configures, uploads and restores WebDAV backups with explicit replacement and restore', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings?fixture=connected');
  await page.getByRole('link', { name: /^WebDAV/ }).click();
  await page.getByLabel('WebDAV 地址').fill('https://dav.example.invalid/account/');
  await page.getByLabel('用户名').fill('fixture');
  const password = page.getByLabel('密码', { exact: true });
  await password.fill('local-fixture-only');
  await page.getByRole('button', { name: '保存 WebDAV 设置' }).click();
  await expect(page.getByRole('status')).toHaveText('WebDAV 设置已保存');
  await expect(password).toHaveValue('');
  await expect(password).toHaveAttribute('placeholder', '已保存');

  await page.getByRole('button', { name: '检查连接' }).click();
  await expect(page.getByRole('status')).toHaveText('WebDAV 已连接，尚无备份');
  const upload = page.getByRole('button', { name: '上传备份' });
  await upload.click();
  await expect(page.getByRole('status')).toHaveText('备份已上传，包含 2 个配置。');
  await upload.click();
  const replace = page.getByRole('dialog', { name: '替换远端备份' });
  await expect(replace).toBeVisible();
  await replace.getByRole('button', { name: '取消' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-web-dav-uploads', '1');
  await upload.click();
  await replace.getByRole('button', { name: '确认替换' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-web-dav-uploads', '2');

  await page.getByRole('link', { name: '从 WebDAV 恢复' }).click();
  await page.getByRole('button', { name: '读取 WebDAV 备份' }).click();
  await expect(page.getByText('可恢复 2 个配置')).toBeVisible();
  await expect(page.getByText('已恢复 2 个配置')).toHaveCount(0);
  await page.getByRole('button', { name: '确认恢复' }).click();
  await expect(page.getByText('已恢复 2 个配置')).toBeVisible();
});
