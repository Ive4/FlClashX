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

test('checks for the signed TUN package and opens setup only after confirmation', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings/connection?fixture=tunNeedsSignedPackage');
  await expect(page.getByText('请安装支持 TUN 的 Windows 签名安装包。')).toBeVisible();
  const install = page.getByRole('button', { name: '安装 TUN', exact: true });
  const dialog = page.getByRole('dialog', { name: '安装 Windows TUN' });
  await expect(dialog).toHaveCount(0);
  await install.click();
  await expect(dialog.getByRole('button', { name: '下载并安装' })).toBeEnabled();
  await dialog.getByRole('button', { name: '取消' }).click();
  await expect(dialog).toHaveCount(0);
  await expect(install).toBeFocused();
  await expect(page.locator('html')).not.toHaveAttribute('data-tun-installer', 'requested');
  await install.click();
  await dialog.getByRole('button', { name: '下载并安装' }).click();
  await expect(dialog.getByRole('status')).toContainText('安装向导已打开');
  await expect(dialog.getByRole('button', { name: '退出当前应用' })).toBeEnabled();
});

test('lets an existing signed TUN installation be used without downloading again', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings/connection?fixture=tunNeedsSignedPackage&installedTunPackage');
  await page.getByRole('button', { name: '安装 TUN', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '安装 Windows TUN' });
  await expect(dialog.getByRole('status')).toContainText('已检测到支持 TUN 的签名版本');
  await expect(dialog.getByRole('button', { name: '下载并安装' })).toHaveCount(0);
  await expect(dialog.getByRole('button', { name: '退出当前应用' })).toBeEnabled();
});

test('reports a missing published TUN package and permits retry', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings/connection?fixture=tunNeedsSignedPackage&noTunRelease');
  await page.getByRole('button', { name: '安装 TUN', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '安装 Windows TUN' });
  const install = dialog.getByRole('button', { name: '下载并安装' });
  await install.click();
  await expect(dialog.getByRole('alert')).toHaveText('暂未发布适用于此设备的 Windows TUN 签名安装包。');
  await expect(install).toBeEnabled();
});

test('keeps the install action out of unrelated Windows TUN failures', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/settings/connection?fixture=tunIntegrationUnavailable');
  await expect(page.getByRole('switch', { name: '虚拟网卡（TUN）' })).toBeDisabled();
  await expect(page.getByRole('button', { name: '安装 TUN', exact: true })).toHaveCount(0);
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
