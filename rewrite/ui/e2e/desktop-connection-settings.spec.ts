import { expect, test } from '@playwright/test';

test('saves the desktop startup and window close preferences at the prototype size', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings/connection?fixture=connected');
  const login = page.getByRole('switch', { name: '开机自启动' });
  const automatic = page.getByRole('switch', { name: '启动时自动连接' });
  const silent = page.getByRole('switch', { name: '静默启动' });
  const background = page.getByRole('switch', { name: '关闭窗口时保持运行' });
  await expect(login).not.toBeChecked();
  await login.click();
  await expect(login).toBeChecked();
  await expect(automatic).not.toBeChecked();
  await expect(silent).not.toBeChecked();
  await expect(background).toBeChecked();
  await automatic.click();
  await expect(automatic).toBeChecked();
  await silent.click();
  await expect(silent).toBeChecked();
  await background.click();
  await expect(background).not.toBeChecked();
  await page.getByRole('link', { name: '设置', exact: true }).first().click();
  await page.getByRole('link', { name: /^连接控制/ }).click();
  await expect(login).toBeChecked();
  await expect(automatic).toBeChecked();
  await expect(silent).toBeChecked();
  await expect(background).not.toBeChecked();
  await login.click();
  await expect(login).not.toBeChecked();
  await expect(automatic).toBeChecked();
});

test('only offers window preferences when the host exposes them', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings/connection?fixture=desktopWindowNoBackground');
  await expect(page.getByRole('switch', { name: '启动时自动连接' })).toBeEnabled();
  await expect(page.getByRole('switch', { name: '开机自启动' })).toHaveCount(0);
  await expect(page.getByRole('switch', { name: '关闭窗口时保持运行' })).toHaveCount(0);
  await expect(page.getByRole('switch', { name: '静默启动' })).toHaveCount(0);
});

test('explains why an unsigned Windows build cannot turn on TUN', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings/connection?fixture=tunNeedsSignedPackage');
  await expect(page.getByText('请安装支持 TUN 的 Windows 签名安装包。')).toBeVisible();
  await expect(page.getByRole('switch', { name: '虚拟网卡（TUN）' })).toBeDisabled();
});

test('lets a user undo a saved TUN change before reconnecting', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings/connection?fixture=reconnect');
  const tun = page.getByRole('switch', { name: '虚拟网卡（TUN）' });
  await expect(tun).toBeChecked();
  await tun.uncheck();
  await page.getByRole('button', { name: '稍后' }).click();
  await expect(tun).toBeEnabled();
  await expect(tun).not.toBeChecked();
  await tun.check();
  await expect(tun).toBeChecked();
  await expect(page.getByRole('button', { name: '重新连接', exact: true })).toHaveCount(0);
});
