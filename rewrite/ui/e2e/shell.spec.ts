import { expect, test, type Page } from '@playwright/test';
import { join } from 'node:path';

const navItems = ['仪表盘', '代理', '配置', '设置'];
const designSize = { width: 440, height: 956 };
const shortSize = { width: 320, height: 640 };
const desktopSize = { width: 1280, height: 800 };

function openHome(page: Page, fixture: string) {
  return page.goto(`/home?fixture=${fixture}`);
}

async function confirmTakeover(page: Page) {
  await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:confirm')));
}

test.describe('after first launch', () => {
  test.beforeEach(async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  });

  test('offers to apply restored subscriptions from the receipt and dashboard', async ({ page }) => {
    await page.goto('/settings/local-backup?fixture=empty');
    await page.getByRole('link', { name: '从本地备份恢复' }).click();
    await page.getByRole('button', { name: '选择本地备份' }).click();
    await expect(page.getByText('可恢复 2 个配置')).toBeVisible();
    await page.getByRole('button', { name: '确认恢复' }).click();
    await expect(page.getByText('已恢复 2 个配置')).toBeVisible();

    const picker = page.getByRole('dialog', { name: '切换订阅' });
    await expect(page.getByRole('link', { name: '选择并应用配置' })).toBeVisible();
    await page.getByRole('link', { name: '选择并应用配置' }).click();
    await expect(picker.getByRole('switch', { name: '启用青屿网络' })).toBeChecked();
    await expect(picker.getByRole('button', { name: '应用配置', exact: true })).toBeEnabled();
    await page.keyboard.press('Escape');
    await page.getByRole('link', { name: '仪表盘', exact: true }).click();

    await expect(page.getByText('配置已保存，待应用')).toBeVisible();
    await expect(page.getByText('导入一份配置即可连接。')).toHaveCount(0);
    await expect(page.getByRole('link', { name: '添加订阅' })).toHaveCount(0);
    const root = page.locator('html');
    await expect(root).not.toHaveAttribute('data-profile-command', /.+/);
    await page.getByRole('button', { name: '应用配置', exact: true }).click();
    await picker.getByRole('button', { name: '应用配置', exact: true }).click();
    await expect(root).toHaveAttribute('data-profile-command', 'apply');
    await expect(picker.getByText('配置将在下次连接时使用')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByText('配置已保存，待应用')).toHaveCount(0);
  });

  test('shows UDP in record details and keeps legacy records readable', async ({ page }) => {
    await page.goto('/records?fixture=diagnostics');
    await page.getByRole('link', { name: /github\.com/ }).click();
    await expect(page.getByText('传输协议', { exact: true })).toBeVisible();
    await expect(page.getByText('UDP', { exact: true })).toBeVisible();
    await page.getByRole('link', { name: '记录', exact: true }).click();
    await page.getByRole('link', { name: /apple\.com/ }).click();
    await expect(page.getByText('apple.com', { exact: true })).toBeVisible();
    await expect(page.getByText('传输协议', { exact: true })).toHaveCount(0);
  });

  for (const size of [shortSize, designSize, desktopSize]) {
    test(`tabs_survive_short_window_and_keyboard ${size.width}×${size.height}`, async ({ page }) => {
      await page.setViewportSize(size);
      await openHome(page, 'connected');
      const mainNav = page.getByRole('navigation', { name: '主导航' });
      await expect(mainNav.getByRole('link')).toHaveText(navItems);
      await expect(mainNav.getByRole('link', { name: '仪表盘' })).toHaveAttribute('aria-current', 'page');
      await expect(mainNav).toBeInViewport();

      await mainNav.getByRole('link', { name: '仪表盘' }).focus();
      for (const name of navItems.slice(1)) {
        await page.keyboard.press('Tab');
        const currentLink = mainNav.getByRole('link', { name });
        await expect(currentLink).toBeFocused();
        await page.keyboard.press('Enter');
        const heading = name === '配置' ? '配置资料库' : name;
        await expect(page.getByRole('heading', { level: 1, name: heading })).toBeVisible();
        await expect(currentLink).toHaveAttribute('aria-current', 'page');
        await expect(currentLink).toBeFocused();
        await expect(mainNav).toBeInViewport();
      }

      await mainNav.getByRole('link', { name: '仪表盘' }).click();
      const currentNode = page.getByRole('link', { name: /已选节点.*自动选择.*香港 01/ });
      await currentNode.focus();
      await page.keyboard.press('Enter');
      await expect(page).toHaveURL(/\/nodes\?source=9007199254740995&group=/);
      await expect(page.getByRole('heading', { name: '代理', level: 1 })).toBeFocused();
      await expect(mainNav.getByRole('link', { name: '代理' })).toHaveAttribute('aria-current', 'page');
      await expect(mainNav).toBeInViewport();
    });
  }

  test('replaces and disables the Windows connection shortcut', async ({ page }) => {
    await page.goto('/settings/connection?fixture=windowsShortcut');
    const section = page.getByRole('region', { name: '快捷键' });
    const shortcut = section.getByRole('textbox', { name: '启动或停止连接' });
    await expect(section.getByRole('alert')).toHaveText('此组合键已被 Windows 或其他应用占用。');
    await expect(shortcut).toBeEnabled();
    await shortcut.fill('Ctrl+Shift+F9');
    await section.getByRole('button', { name: '保存' }).click();
    await expect(section.getByRole('alert')).toHaveCount(0);
    await expect(shortcut).toHaveValue('Ctrl+Shift+F9');
    await expect(section.getByRole('button', { name: '保存' })).toBeDisabled();

    await page.reload();
    await expect(shortcut).toHaveValue('Ctrl+Shift+F9');
    await expect(section.getByRole('alert')).toHaveCount(0);
    await section.getByRole('button', { name: '停用' }).click();
    await expect(shortcut).toHaveValue('');
    await expect(section).toContainText('未启用。');
    await page.reload();
    await expect(section).toContainText('未启用。');
    await expect(section.getByRole('alert')).toHaveCount(0);
  });

  test('alternates shortcut and User-Agent saves with both drafts on the same page', async ({ page }) => {
    await page.goto('/settings/connection?fixture=windowsShortcut&holdSettings');
    const shortcutSection = page.getByRole('region', { name: '快捷键' });
    const downloadSection = page.getByRole('region', { name: '订阅下载' });
    const shortcut = shortcutSection.getByRole('textbox', { name: '启动或停止连接' });
    const agent = downloadSection.getByRole('textbox', { name: '订阅 User-Agent' });
    const shortcutSave = shortcutSection.getByRole('button', { name: '保存' });
    const agentSave = downloadSection.getByRole('button', { name: '保存' });
    const html = page.locator('html');
    const completeSave = () => page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:settings')));

    await agent.fill('clash-verge/v2.4.2');
    await shortcut.fill('Ctrl+Shift+F9');
    await shortcutSave.click();
    await expect(html).toHaveAttribute('data-settings-save', 'shortcut');
    await expect.soft(agentSave).toBeDisabled({ timeout: 500 });
    await completeSave();
    await expect(html).toHaveAttribute('data-settings-save', 'saved');
    await expect(html).toHaveAttribute('data-settings-read', 'pending');
    await expect(agentSave).toBeDisabled();
    await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:settings-read')));
    await expect(shortcutSave).toBeDisabled();
    await expect(agent).toHaveValue('clash-verge/v2.4.2');

    await shortcut.fill('Ctrl+Shift+F10');
    await agentSave.click();
    await expect(html).toHaveAttribute('data-settings-save', 'userAgent');
    await expect.soft(shortcutSave).toBeDisabled({ timeout: 500 });
    await completeSave();
    await expect(html).toHaveAttribute('data-settings-save', 'saved');
    await expect(agentSave).toBeDisabled();
    await expect(shortcut).toHaveValue('Ctrl+Shift+F10');

    await shortcutSave.click();
    await expect(html).toHaveAttribute('data-settings-save', 'shortcut');
    await completeSave();
    await expect(html).toHaveAttribute('data-settings-save', 'saved');
    await expect(shortcutSave).toBeDisabled();
    await expect(agent).toHaveValue('clash-verge/v2.4.2');
    await expect(shortcutSection.getByRole('alert')).toHaveCount(0);
    await expect(downloadSection.getByRole('alert')).toHaveCount(0);

    await shortcut.fill('Ctrl+Shift+F8');
    await shortcutSave.click();
    await expect(html).toHaveAttribute('data-settings-save', 'shortcut');
    await completeSave();
    await expect(shortcutSection.getByRole('alert')).toHaveText('此组合键已被 Windows 或其他应用占用。');
    await expect(downloadSection.getByRole('alert')).toHaveCount(0);
  });

  test('connection_uses_confirmed_takeover', async ({ page }) => {
    await openHome(page, 'start');
    const toggle = page.getByRole('switch', { name: '连接' });
    await expect(toggle).not.toBeChecked();
    await toggle.click();
    await expect(page.getByText('接管未生效', { exact: true })).toBeVisible();
    await expect(toggle).not.toBeChecked();
    await confirmTakeover(page);
    await expect(page.getByText('已保护 · 运行中', { exact: true })).toBeVisible();
    await expect(toggle).toBeChecked();
    await toggle.click();
    await expect(page.getByText('未连接', { exact: true })).toBeVisible();
    await expect(toggle).not.toBeChecked();
  });

  test('keeps controls consistent when receipts arrive before runtime events', async ({ page }) => {
    await openHome(page, 'receiptFirst');
    const toggle = page.getByRole('switch', { name: '连接' });
    const receipt = page.locator('html');
    await toggle.click();
    await expect(receipt).toHaveAttribute('data-receipt', 'start');
    await expect(toggle).not.toBeChecked();
    await expect(toggle).toBeDisabled();
    await expect(page.getByRole('button', { name: '停止', exact: true })).toBeEnabled();
    await confirmTakeover(page);
    await expect(toggle).toBeChecked();
    await toggle.click();
    await expect(receipt).toHaveAttribute('data-receipt', 'stop');
    await expect(toggle).toBeChecked();
    await page.evaluate(() => new Promise<void>((resolve) => {
      window.dispatchEvent(new Event('flclash:e2e:traffic'));
      requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
    }));
    await expect(toggle).toBeDisabled();
    await confirmTakeover(page);
    await expect(toggle).toBeEnabled();
    await expect(toggle).not.toBeChecked();
  });

  test('allows a new start after cancelling before the host starts', async ({ page }) => {
    await openHome(page, 'receiptFirst');
    const toggle = page.getByRole('switch', { name: '连接' });
    await toggle.click();
    await expect(page.locator('html')).toHaveAttribute('data-receipt', 'start');
    await page.getByRole('button', { name: '停止', exact: true }).click();
    await expect(page.locator('html')).toHaveAttribute('data-receipt', 'stop');
    await expect(toggle).not.toBeChecked();
    await expect(toggle).toBeEnabled();
  });

  test('waits for Stop when an earlier Start took over before the cancellation receipt', async ({ page }) => {
    await openHome(page, 'startOverlapsStop');
    const toggle = page.getByRole('switch', { name: '连接' });
    await toggle.click();
    await expect(page.locator('html')).toHaveAttribute('data-receipt', 'start');
    await page.getByRole('button', { name: '停止', exact: true }).click();
    await expect(page.locator('html')).toHaveAttribute('data-receipt', 'stop');
    await expect(toggle).toBeChecked();
    await expect(toggle).toBeDisabled();
    await confirmTakeover(page);
    await expect(toggle).not.toBeChecked();
    await expect(toggle).toBeEnabled();
  });

  test('keeps Stop pending when the Start events are queued behind its receipt', async ({ page }) => {
    await openHome(page, 'queuedStartAtStopReceipt');
    const toggle = page.getByRole('switch', { name: '连接' });
    const root = page.locator('html');
    await toggle.click();
    await expect(root).toHaveAttribute('data-receipt', 'start');
    await page.getByRole('button', { name: '停止', exact: true }).click();
    await expect(root).toHaveAttribute('data-receipt', 'stop');
    await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:deliver-start')));
    await expect(toggle).toBeChecked();
    await expect(toggle).toBeDisabled();
    await confirmTakeover(page);
    await expect(toggle).not.toBeChecked();
    await expect(toggle).toBeEnabled();
  });

  test('releases Stop after the host coalesces it in the already suspended state', async ({ page }) => {
    await openHome(page, 'stopAfterSuspend');
    const toggle = page.getByRole('switch', { name: '连接' });
    await expect(toggle).toBeChecked();
    await toggle.evaluate((element: HTMLElement) => {
      window.dispatchEvent(new Event('flclash:e2e:suspend'));
      element.click();
    });
    await expect(page.locator('html')).toHaveAttribute('data-receipt', 'stop');
    await expect(page.getByText('连接已挂起', { exact: true })).toBeVisible();
    await expect(page.getByRole('button', { name: '停止', exact: true })).toBeEnabled();
  });

  test('keeps Stop pending when a fresh snapshot still reports the same failed phase', async ({ page }) => {
    await page.clock.install();
    await openHome(page, 'failedWithTakeover');
    const toggle = page.getByRole('switch', { name: '连接' });
    const root = page.locator('html');
    await expect(toggle).toBeChecked();
    await expect(root).toHaveAttribute('data-snapshot-reads', '1');
    await toggle.click();
    await expect(root).toHaveAttribute('data-receipt', 'stop');
    await expect(root).toHaveAttribute('data-snapshot-reads', '2');
    await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:traffic')));
    await page.clock.runFor(4_100);
    await expect(root).toHaveAttribute('data-snapshot-reads', '3');
    await expect(toggle).toBeChecked();
    await expect(toggle).toBeDisabled();
    await confirmTakeover(page);
    await expect(toggle).not.toBeChecked();
    await expect(toggle).toBeEnabled();
  });

  test('does not present an arbitrary group selection as the active exit', async ({ page }) => {
    await openHome(page, 'ambiguous');
    const nodes = page.getByRole('link', { name: /当前路由.*按规则分流/ });
    await expect(nodes).toBeVisible();
    await expect(nodes).not.toContainText('香港 01');
    await expect(nodes).not.toContainText('东京 02');
    await expect(nodes).not.toContainText('32 ms');
  });

  test('explains how to recover a failed takeover while another is active', async ({ page }) => {
    await openHome(page, 'partial');
    await page.getByRole('link', { name: /连接详情.*部分接管失败/ }).click();
    await expect(page.getByText('关闭连接会同时停止已生效的 TUN。')).toBeVisible();
    await expect(page.getByRole('link', { name: '返回首页' })).toBeEnabled();
  });

  test('starts a local connection and shows where applications can use it at the prototype size', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openHome(page, 'localStart');
    const connection = page.getByRole('switch', { name: '连接' });
    await expect(page.getByRole('link', { name: /当前路由.*暂无运行节点/ })).toBeInViewport();
    await expect(connection).toHaveCSS('width', '64px');
    await expect(connection).toHaveCSS('height', '64px');
    await expect(connection).not.toBeChecked();
    await connection.click();
    await expect(connection).toBeChecked();
    await expect(page.getByText('本地代理已开启', { exact: true })).toBeVisible();
    await expect(page.getByText('127.0.0.1:17950', { exact: true })).toBeVisible();
    await expect(page.getByText('在需要代理的应用中填写此地址。', { exact: true })).toBeVisible();
    const screenshotDir = process.env.FLCLASH_E2E_SCREENSHOTS;
    if (screenshotDir) await page.screenshot({ path: join(screenshotDir, 'home-390x844-local-proxy.png') });
    const direct = page.getByRole('region', { name: '出站', exact: true }).getByRole('button', { name: '直连' });
    await direct.click();
    await expect(direct).toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByRole('link', { name: /当前路由.*直连/ })).toBeVisible();
    await connection.click();
    await expect(connection).not.toBeChecked();
    await expect(page.getByText('未连接', { exact: true })).toBeVisible();
    await expect(page.getByText('127.0.0.1:17950', { exact: true })).toHaveCount(0);
  });

  test('offers a temporary port and retries with the connection mode the user selected', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openHome(page, 'portConflict');
    const systemProxy = page.getByRole('switch', { name: '使用 Windows 系统代理' });
    const connection = page.getByRole('switch', { name: '连接', exact: true });
    await page.getByRole('button', { name: /流量接管/ }).click();
    await systemProxy.click();
    await page.keyboard.press('Escape');
    await connection.click();
    await expect(page.getByRole('alert')).toContainText('本地代理端口 7890 已被占用');
    await expect(connection).not.toBeChecked();
    await expect(page.locator('html')).not.toHaveAttribute('data-runtime-command');
    await expect(page.getByText('备用端口仅用于本次连接。')).toBeVisible();
    await page.getByRole('button', { name: '改用 7891 并重试' }).click();
    await expect(connection).toBeChecked();
    await expect(page.getByText('系统代理已开启', { exact: true })).toBeVisible();
    await expect(page.locator('html')).toHaveAttribute('data-runtime-command', 'retryWithPort:7891:true');
    await expect(page.locator('html')).not.toHaveAttribute('data-settings-command');
  });

  test('offers manual settings when no replacement port is available', async ({ page }) => {
    await openHome(page, 'portConflictWithoutAlternative');
    await page.getByRole('switch', { name: '连接', exact: true }).click();
    await expect(page.getByRole('alert')).toContainText('本地代理端口 7890 已被占用');
    await expect(page.getByRole('button', { name: /并重试/ })).toHaveCount(0);
    await page.getByRole('link', { name: '手动设置端口' }).click();
    await expect(page.getByRole('textbox', { name: '混合端口' })).toHaveValue('');
    await expect(page.locator('html')).not.toHaveAttribute('data-settings-command');
  });

  test('explains a confirmed Core exit and offers reconnection', async ({ page }) => {
    await openHome(page, 'coreExit');
    await expect(page.getByText('代理核心已意外退出。点击「连接」可重试。')).toBeVisible();
    const connection = page.getByRole('switch', { name: '连接', exact: true });
    await expect(connection).not.toBeChecked();
    await connection.click();
    await expect(connection).toBeChecked();
    await expect(page.getByText('本地代理已开启', { exact: true })).toBeVisible();

    await openHome(page, 'coreDisconnected');
    await expect(page.getByText('网络或宿主暂不可用')).toBeVisible();
    await expect(page.getByText('代理核心已意外退出。点击「连接」可重试。')).toHaveCount(0);
  });

  test('explains a connection timeout and lets the user retry', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openHome(page, 'startDeadline');
    await expect(page.getByText('连接启动超时。请稍候重试，或打开连接诊断查看详情。')).toBeVisible();
    const connection = page.getByRole('switch', { name: '连接', exact: true });
    await expect(connection).not.toBeChecked();
    await connection.click();
    await expect(connection).toBeChecked();
    await expect(page.getByText('本地代理已开启', { exact: true })).toBeVisible();
  });

  test('distinguishes an unconfirmed Core exit from a lost connection', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openHome(page, 'processExitUnconfirmed');
    await expect(page.getByText('旧代理核心尚未确认退出。请稍候重试，或打开连接诊断查看详情。')).toBeVisible();
    await expect(page.getByText('代理核心已意外退出。点击「连接」可重试。')).toHaveCount(0);
    await page.getByRole('link', { name: '查看连接诊断' }).click();
    await expect(page).toHaveURL(/\/records\?feed=logs/);
  });

  test('describes the broken configuration and opens the repair page', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openHome(page, 'invalidConnectionProfile');
    const connection = page.getByRole('switch', { name: '连接', exact: true });
    await connection.click();
    await expect(page.getByRole('alert')).toContainText('所选订阅的代理组无法加载');
    await expect(connection).not.toBeChecked();
    await page.getByRole('link', { name: '检查订阅' }).click();
    await expect(page.getByRole('link', { name: '添加订阅' })).toBeVisible();
  });

  test('starts Windows system proxy only when the user opts in', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openHome(page, 'windowsProxyChoice');
    const useSystemProxy = page.getByRole('switch', { name: '使用 Windows 系统代理' });
    const connection = page.getByRole('switch', { name: '连接', exact: true });
    const takeover = page.getByRole('button', { name: /流量接管/ });
    await expect(useSystemProxy).toHaveCount(0);
    await takeover.click();
    await expect(useSystemProxy).not.toBeChecked();
    await page.keyboard.press('Escape');
    await expect(takeover).toBeFocused();
    await connection.click();
    await expect(page.getByText('本地代理已开启', { exact: true })).toBeVisible();
    await connection.click();
    await expect(connection).not.toBeChecked();

    await takeover.click();
    await useSystemProxy.click();
    await page.getByRole('button', { name: '关闭', exact: true }).click();
    await connection.click();
    await expect(page.getByText('系统代理已开启', { exact: true })).toBeVisible();
    await expect(takeover).toContainText('系统代理');
    await expect(connection).toBeChecked();
    await connection.click();
    await expect(page.getByText('未连接', { exact: true })).toBeVisible();
  });

  for (const scenario of [
    { fixture: 'local', status: '本地代理已开启', detail: '系统流量未接管', checked: true },
    { fixture: 'partial', status: '部分接管失败', detail: '系统代理接管失败', checked: true },
    { fixture: 'takeoverFailed', status: '部分接管失败', detail: '系统代理接管失败', checked: false },
  ]) {
    test(`shows the actual takeover in ${scenario.fixture}`, async ({ page }) => {
      await openHome(page, scenario.fixture);
      await expect(page.getByText(scenario.status, { exact: true })).toBeVisible();
      await expect(page.getByText(scenario.detail, { exact: true })).toBeVisible();
      await expect(page.getByRole('switch', { name: '连接' })).toHaveAttribute('aria-checked', String(scenario.checked));
      if (!scenario.checked) await expect(page.getByRole('button', { name: '停止' })).toBeEnabled();
    });
  }

  test('a stop can supersede a start awaiting permission', async ({ page }) => {
    await openHome(page, 'permission');
    await page.getByRole('switch', { name: '连接' }).click();
    await expect(page.getByText('等待授权', { exact: true })).toBeVisible();
    await expect(page.getByRole('switch', { name: '连接' })).not.toBeChecked();
    await page.getByRole('button', { name: '停止' }).click();
    await expect(page.getByText('未连接', { exact: true })).toBeVisible();
    await confirmTakeover(page);
    await expect(page.getByRole('switch', { name: '连接' })).not.toBeChecked();
    await expect(page.getByText('未连接', { exact: true })).toBeVisible();
  });

  test('shows denied permission and rollback separately', async ({ page }) => {
    await openHome(page, 'denied');
    await expect(page.getByText('权限被拒绝', { exact: true })).toBeVisible();
    await expect(page.getByRole('button', { name: '检查授权' })).toBeEnabled();
    await openHome(page, 'rollback');
    await expect(page.getByText('当前沿用上次成功', { exact: true })).toBeVisible();
    await expect(page.getByRole('switch', { name: '连接' })).toBeChecked();
    await page.getByRole('link', { name: '查看错误' }).click();
    await expect(page.getByText('配置验证失败', { exact: true })).toBeVisible();
  });

  test('shows the active subscription after a partial apply', async ({ page }) => {
    await openHome(page, 'partialApply');
    await expect(page.getByRole('switch', { name: '连接' })).toBeChecked();
    await expect(page.getByText('部分订阅未生效', { exact: true })).toBeVisible();
    await expect(page.getByText('当前沿用上次成功', { exact: true })).toHaveCount(0);
    await page.getByRole('button', { name: '当前订阅，星河网络' }).click();
    const picker = page.getByRole('dialog', { name: '切换订阅' });
    await expect(picker.getByRole('button', { name: '青屿网络' })).toHaveAttribute('aria-pressed', 'true');
    await expect(picker.getByRole('button', { name: '星河网络 当前使用' })).toBeVisible();
    await page.keyboard.press('Escape');
    await page.getByRole('link', { name: '检查订阅' }).click();
    const skipped = page.getByRole('article').filter({ has: page.getByRole('heading', { name: '青屿网络' }) });
    await expect(skipped.getByText('所选订阅的代理组无法加载。请检查代理组引用的节点或代理组。', { exact: true })).toBeVisible();
    await expect(skipped.getByText('当前使用', { exact: true })).toHaveCount(0);
    const active = page.getByRole('article').filter({ has: page.getByRole('heading', { name: '星河网络' }) });
    await expect(active.getByText('当前使用', { exact: true })).toBeVisible();
    await page.goBack();
    await page.getByRole('switch', { name: '连接' }).click();
    await expect(page.getByText('未连接', { exact: true })).toBeVisible();
    await expect(page.getByText('上次连接跳过了部分订阅', { exact: true })).toBeVisible();
  });

  test('plain browser entry exposes an unavailable host', async ({ page }) => {
    await page.goto('/home');
    await expect(page.getByText('无法连接宿主', { exact: true })).toBeVisible();
    await expect(page.getByRole('button', { name: '重新读取' })).toBeEnabled();
    await expect(page.getByRole('switch')).toHaveCount(0);
  });

  test('keeps the short-window scroll position and bottom navigation through resize', async ({ page }) => {
    await page.setViewportSize(shortSize);
    await openHome(page, 'connected');
    await expect(page.getByRole('link', { name: /github\.com/ })).toBeAttached();
    const main = page.getByRole('main');
    await main.evaluate((element) => { element.scrollTop = 100; });
    const scroll = await main.evaluate((element) => element.scrollTop);
    expect(scroll).toBeGreaterThan(0);
    await page.setViewportSize({ width: 360, height: 640 });
    await expect.poll(() => main.evaluate((element) => element.scrollTop)).toBe(scroll);
    const nav = page.getByRole('navigation', { name: '主导航' });
    await expect(nav.getByRole('link', { name: '仪表盘' })).toHaveAttribute('aria-current', 'page');
    await expect(nav).toBeInViewport();
  });

  test('connected design comparison at full, short and enlarged-text sizes', async ({ page }) => {
    await page.setViewportSize(designSize);
    await openHome(page, 'connected');
    await expect(page.getByRole('heading', { name: '连接摘要', level: 1, exact: true })).toBeVisible();
    await expect(page.getByText('3.6 MB/s', { exact: true })).toBeVisible();
    await expect(page.getByText('520 KB/s', { exact: true })).toBeVisible();
    await expect(page.getByText('32 ms', { exact: true })).toBeVisible();
    await expect(page.getByRole('region', { name: '出站', exact: true }).getByRole('button', { name: '规则' }))
      .toHaveAttribute('aria-pressed', 'true');
    await expect(page.getByRole('region', { name: '网络概览' }).getByRole('link', { name: '生效配置 青屿网络 +1' }))
      .toHaveAttribute('href', '/profiles?from=home');
    await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:traffic')));
    await expect(page.getByRole('img', { name: '近期下载与上传速率' })).toBeVisible();
    await expect(page.getByRole('button', { name: '当前订阅，青屿网络' })).toBeVisible();
    await expect(page.getByRole('link', { name: /wikipedia\.org/ })).toBeVisible();

    const screenshotDir = process.env.FLCLASH_E2E_SCREENSHOTS;
    if (screenshotDir) await page.screenshot({ path: join(screenshotDir, 'home-440x956-light.png') });

    await page.setViewportSize(shortSize);
    await page.emulateMedia({ colorScheme: 'dark' });
    const nav = page.getByRole('navigation', { name: '主导航' });
    await expect(nav).toBeInViewport();
    if (screenshotDir) await page.screenshot({ path: join(screenshotDir, 'home-320x640-dark.png') });

    await page.addStyleTag({ content: 'html { font-size: 200%; }' });
    await expect(nav).toBeInViewport();
    const node = page.getByRole('link', { name: /已选节点.*自动选择.*香港 01/ });
    await node.focus();
    await expect(node).toBeInViewport();
    await expect.poll(() => node.getByText('香港 01', { exact: true }).evaluate((element) => (
      element.getBoundingClientRect().height / parseFloat(getComputedStyle(element).lineHeight)
    ))).toBeLessThanOrEqual(2);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(shortSize.width);
    if (screenshotDir) await page.screenshot({ path: join(screenshotDir, 'home-320x640-text-200.png') });
  });
});

test('first launch gates subscription entry until the versioned disclaimer is accepted', async ({ page }) => {
  await openHome(page, 'empty');
  await expect(page.getByRole('heading', { name: '免责声明' })).toBeVisible();
  await expect(page.getByRole('link', { name: '添加订阅' })).toHaveCount(0);
  await page.getByRole('button', { name: '同意并继续' }).click();
  await expect(page.getByRole('link', { name: '添加订阅' })).toBeVisible();
  await page.reload();
  await page.getByRole('link', { name: '添加订阅' }).click();
  await expect(page).toHaveURL(/\/profiles\/import$/);
  await expect(page.getByRole('heading', { name: '添加订阅' })).toBeVisible();
});
