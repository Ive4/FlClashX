import { expect, test } from '@playwright/test';

test('applies a restored theme immediately and keeps a later explicit choice', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'light' });
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings/legacy-restore?fixture=legacyAppearance');
  const restoreThemeSwitch = page.getByRole('switch', { name: '外观主题与订阅下载设置' });
  const chooseBackup = page.getByRole('button', { name: '选择旧版数据库或备份' });
  const confirm = page.getByRole('button', { name: '确认恢复' });
  const openAppearance = page.getByRole('link', { name: '查看外观设置' });
  const clearTheme = page.getByRole('button', { name: '跟随系统' });

  await expect(restoreThemeSwitch).not.toBeChecked();
  await restoreThemeSwitch.click();
  await chooseBackup.click();
  await expect(page.getByText('确认后将恢复备份中的主题。')).toBeVisible();
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(243, 243, 243)');
  await confirm.click();
  await expect(page.getByText('已恢复备份中的主题。')).toBeVisible();
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(26, 26, 26)');
  await openAppearance.click();
  await expect(page.getByRole('button', { name: '深色' })).toHaveAttribute('aria-pressed', 'true');
  await clearTheme.click();
  await expect(clearTheme).toHaveAttribute('aria-pressed', 'true');
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(243, 243, 243)');

  await page.getByRole('link', { name: '设置', exact: true }).first().click();
  await page.getByRole('link', { name: '恢复旧版订阅' }).click();
  await restoreThemeSwitch.click();
  await chooseBackup.click();
  await expect(page.getByText('保留本机已选择的主题。', { exact: true })).toBeVisible();
  await confirm.click();
  await expect(page.getByText('保留本机已选择的主题。', { exact: true })).toBeVisible();
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(243, 243, 243)');
});
