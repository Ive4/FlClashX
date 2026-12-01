import { expect, test } from '@playwright/test';

test('retains dashboard card choices while the diagnostic action opens the host log feed', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/home?fixture=connected');
  await page.getByRole('button', { name: '编辑仪表盘' }).click();
  const sheet = page.getByRole('dialog', { name: '编辑仪表盘' });
  await sheet.getByRole('button', { name: '移除最近连接' }).click();
  await sheet.getByRole('button', { name: '完成' }).click();
  await page.reload();
  await expect(page.getByRole('heading', { name: '最近连接' })).toHaveCount(0);
  await page.getByRole('button', { name: '编辑仪表盘' }).click();
  await sheet.getByRole('button', { name: '恢复默认' }).click();
  await sheet.getByRole('button', { name: '完成' }).click();
  await expect(page.getByRole('heading', { name: '最近连接' })).toBeVisible();
  await page.getByRole('link', { name: '查看连接诊断' }).click();
  await expect(page).toHaveURL(/\/records\?feed=logs$/);
});
