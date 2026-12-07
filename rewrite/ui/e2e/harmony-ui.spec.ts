import { expect, test, type Page } from '@playwright/test';

test.use({ viewport: { width: 390, height: 844 } });

function tab(page: Page, name: string) {
  return page.getByRole('navigation', { name: '主导航' }).getByRole('link', { name, exact: true });
}

test('renders the 390px UI and changes displayed connection state without invoking Tauri', async ({ page, baseURL }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', { value: {
      invoke() {
        document.documentElement.setAttribute('data-unexpected-invoke', '');
        throw new Error('The UI sample must not invoke a native command');
      },
    } });
  });
  const requests: string[] = [];
  const localOrigin = new URL(baseURL ?? 'http://127.0.0.1:4179').origin;
  page.on('request', (request) => {
    if (new URL(request.url()).origin !== localOrigin) requests.push(request.url());
  });
  await page.goto('/home');
  await expect(page.getByRole('button', { name: '关闭窗口' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: '编辑仪表盘' })).toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
  await expect(page.getByRole('link', { name: '查看连接诊断' })).toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
  await expect(page.getByRole('navigation').getByRole('link')).toHaveText(['仪表盘', '代理', '配置', '设置']);
  await expect(page.getByRole('link', { name: '连接详情，已连接' })).toBeVisible();
  await expect(page.getByRole('link', { name: /当前路由.*按规则分流/ })).toBeVisible();
  await expect(page.getByRole('region', { name: '网络流量' }).getByText('上传', { exact: true })).toHaveCount(1);
  await expect(page.getByRole('region', { name: '网络流量' }).getByText('下载', { exact: true })).toHaveCount(1);
  const status = await page.getByRole('link', { name: '连接详情，已连接' }).boundingBox();
  const traffic = await page.getByRole('region', { name: '网络流量' }).boundingBox();
  const outbound = await page.getByRole('region', { name: '出站', exact: true }).boundingBox();
  if (!status || !traffic || !outbound) throw new Error('The phone dashboard must show connection status, traffic and routing');
  expect(status.y + status.height).toBeLessThan(traffic.y);
  expect(traffic.y + traffic.height).toBeLessThan(outbound.y);
  expect(await page.evaluate(() => window.innerWidth)).toBe(390);
  await expect(page.locator('main')).toHaveCSS('scrollbar-width', 'none');
  expect(await page.locator('.page-width').evaluate((column) => column.getBoundingClientRect().width)).toBeLessThanOrEqual(390);
  await page.getByRole('button', { name: '断开', exact: true }).click();
  await expect(page.getByRole('link', { name: '连接详情，未连接' })).toBeVisible();
  await page.getByRole('button', { name: '连接', exact: true }).click();
  await expect(page.getByRole('link', { name: '连接详情，已连接' })).toBeVisible();
  await tab(page, '设置').click();
  await page.getByRole('link', { name: '应用代理 3 条规则' }).click();
  await expect(page.getByRole('link', { name: /接管范围/ })).toBeVisible();
  expect(await page.locator('html').getAttribute('data-unexpected-invoke')).toBeNull();
  expect(requests).toEqual([]);
  await page.goto('/?scenario=empty');
  await expect(page.getByRole('link', { name: '添加配置', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: '连接', exact: true })).toHaveCount(0);
});

test('opens the Flutter-style import menu and uses the link sheet over the configuration list', async ({ page }) => {
  await page.goto('/profiles');
  const add = page.getByRole('button', { name: '添加配置', exact: true });
  await add.focus();
  await page.keyboard.press('Enter');
  const menu = page.getByRole('menu', { name: '添加配置' });
  await expect(menu.getByRole('menuitem')).toHaveText(['二维码', '文件', '链接', '本地代理', '自定义']);
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  const sheet = page.getByRole('dialog', { name: '从链接导入' });
  await expect(sheet).toBeVisible();
  await expect(page).toHaveURL(/\/profiles$/);
  await expect(sheet.getByRole('button', { name: '添加配置' })).toBeDisabled();
  await expect(sheet.getByLabel('age 私钥', { exact: true })).toHaveAttribute('type', 'password');
  await sheet.getByRole('button', { name: '显示私钥' }).click();
  await expect(sheet.getByLabel('age 私钥', { exact: true })).toHaveAttribute('type', 'text');
  await page.keyboard.press('Escape');
  await expect(sheet).toHaveCount(0);
  await expect(add).toBeFocused();
});

test('keeps the applied configuration summary when showing a pending or failed UI state', async ({ page }) => {
  await page.goto('/?scenario=apply-error');
  const summary = page.getByRole('link', { name: '生效配置 日常网络', exact: true });
  await expect(summary).toBeVisible();
  await summary.click();
  await expect(page.getByRole('switch', { name: '启用日常网络' })).toBeChecked();
  await expect(page.getByRole('switch', { name: '启用工作网络' })).toBeChecked();
  await page.getByRole('button', { name: '应用配置', exact: true }).click();
  await expect(page.getByRole('alert')).toContainText('应用失败');
  await page.getByRole('button', { name: '重试', exact: true }).click();
  await expect(page.getByRole('status')).toContainText('配置已生效');
  await page.getByRole('main').getByRole('link', { name: '仪表盘', exact: true }).click();
  await expect(page.getByRole('link', { name: '生效配置 日常网络 +1', exact: true })).toBeVisible();
});

test('shows the same application rules from settings and home and separates duplicate group names', async ({ page }) => {
  await page.goto('/settings');
  await page.getByRole('link', { name: '应用代理 3 条规则' }).click();
  await page.getByRole('link', { name: '应用与分流 3 条规则' }).click();
  const dialog = page.getByRole('dialog');
  await page.getByRole('main').getByRole('button', { name: '添加应用', exact: true }).first().click();
  await dialog.getByRole('searchbox', { name: '搜索应用' }).fill('firefox');
  await dialog.getByRole('button', { name: /^Firefox/ }).click();
  await dialog.getByLabel('分流方式').selectOption('reject');
  await dialog.getByRole('button', { name: '保存', exact: true }).click();
  await expect(page.getByRole('heading', { name: '4 条规则' })).toBeVisible();
  await expect(page.getByRole('navigation', { name: '主导航' })).toHaveCount(0);
  await page.getByRole('link', { name: '应用代理', exact: true }).click();
  await page.getByRole('link', { name: '设置', exact: true }).click();
  await tab(page, '仪表盘').click();
  await page.getByRole('link', { name: '应用分流 4 条规则' }).click();
  await expect(page.getByRole('button', { name: 'Firefox 拒绝' })).toBeVisible();

  await page.getByRole('button', { name: '企业微信 直连' }).click();
  await dialog.getByLabel('分流方式').selectOption('group');
  const groups = dialog.getByRole('combobox', { name: '策略组' });
  await expect(groups.locator('optgroup[label="日常网络"] option[value="daily-chat"]')).toHaveText('通讯组');
  await expect(groups.locator('optgroup[label="工作网络"] option[value="work-chat"]')).toHaveText('通讯组');
  await groups.selectOption('work-chat');
  await dialog.getByRole('button', { name: '保存', exact: true }).click();
  await expect(page.getByRole('heading', { name: '4 条规则' })).toBeVisible();

  const edited = page.getByRole('button', { name: '企业微信 工作网络 › 通讯组' });
  await edited.click();
  await dialog.getByLabel('分流方式').selectOption('direct');
  await page.keyboard.press('Escape');
  await expect(edited).toBeVisible();
  await page.getByRole('button', { name: 'Firefox 拒绝' }).click();
  await dialog.getByRole('button', { name: '移除规则' }).click();
  await dialog.getByRole('button', { name: '确认移除' }).click();
  await expect(page.getByRole('heading', { name: '3 条规则' })).toBeVisible();
  await page.getByRole('link', { name: '请求记录', exact: true }).click();
  await page.getByRole('link', { name: /^work\.weixin\.example/ }).click();
  await expect(page.getByText('实际出口', { exact: true })).toBeVisible();
  await expect(page.getByText('直连', { exact: true }).last()).toBeVisible();
});

test('shows package or process controls from the sample platform at the same width', async ({ page }) => {
  await page.goto('/settings/applications');
  await page.getByRole('link', { name: /^接管范围/ }).click();
  await expect(page.getByText('com.tencent.wework', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: '允许名单' })).toHaveAttribute('aria-pressed', 'true');
  await expect(page.getByRole('link', { name: '应用代理', exact: true })).toBeVisible();

  await page.goto('/settings/applications?platform=windows');
  await expect(page.getByText(/开启虚拟网卡/)).toBeVisible();
  await page.getByRole('link', { name: /^桌面进程匹配/ }).click();
  await expect(page.getByText('WXWork.exe', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: '可执行文件路径', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: '允许名单' })).toHaveCount(0);
});

test('selects a long node and keeps latency and the selection mark visible at 200% text', async ({ page }) => {
  await page.goto('/home');
  await tab(page, '设置').click();
  await page.getByRole('link', { name: /^主题/ }).click();
  await page.getByRole('combobox', { name: '文本大小' }).selectOption('200%');
  await page.getByRole('link', { name: '设置', exact: true }).click();
  await tab(page, '仪表盘').click();
  await page.getByRole('button', { name: '全局', exact: true }).click();
  await page.getByRole('link', { name: /^当前路由/ }).click();
  const node = page.getByRole('button', { name: /^日本东京 · 企业专线/ });
  await node.click();
  await expect(node).toHaveAttribute('aria-pressed', 'true');
  const metrics = await node.evaluate((row) => {
    const name = row.querySelector('.ui-node-name')?.getBoundingClientRect();
    const delay = row.querySelector('.ui-node-delay')?.getBoundingClientRect();
    const mark = row.querySelector('.ui-node-mark')?.getBoundingClientRect();
    return !!name && !!delay && !!mark && name.right <= delay.left && delay.right <= mark.left;
  });
  expect(metrics).toBe(true);
  expect(await page.locator('main').evaluate((main) => main.scrollWidth - main.clientWidth)).toBe(0);
  await page.getByRole('main').getByRole('link', { name: '仪表盘', exact: true }).click();
  await expect(page.getByRole('link', { name: /当前路由.*跨境办公/ })).toBeVisible();
});

test('keeps the last settings row above the dock and presents solid glass and dark appearance', async ({ page }) => {
  await page.goto('/settings');
  await page.getByRole('button', { name: '语言 简体中文' }).click();
  const language = page.getByRole('menu', { name: '语言' });
  await expect(language.getByRole('menuitemradio', { name: '简体中文' })).toHaveAttribute('aria-checked', 'true');
  await language.getByRole('menuitemradio', { name: '跟随系统' }).click();
  await expect(page.getByRole('button', { name: '语言 跟随系统' })).toBeVisible();
  const main = page.getByRole('main');
  await page.mouse.move(150, 430);
  await page.mouse.wheel(0, 350);
  await expect.poll(() => main.evaluate((element) => element.scrollTop)).toBeGreaterThan(0);
  const about = page.getByRole('link', { name: '关于', exact: true });
  await about.scrollIntoViewIfNeeded();
  await page.locator('main').evaluate((main) => main.scrollTo(0, main.scrollHeight));
  const aboutBox = await about.boundingBox();
  const dockBox = await page.getByRole('navigation').boundingBox();
  expect(aboutBox && dockBox && aboutBox.y + aboutBox.height < dockBox.y).toBe(true);

  await page.getByRole('link', { name: /^主题/ }).click();
  await expect(page.getByRole('heading', { name: '主题模式' })).toBeVisible();
  await page.getByRole('button', { name: '浅色', exact: true }).click();
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(243, 243, 243)');
  await page.getByRole('button', { name: '深色', exact: true }).click();
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(26, 26, 26)');
  await page.getByRole('switch', { name: '减少透明度', exact: true }).check();
  await page.getByRole('switch', { name: '减少动态效果', exact: true }).check();
  await expect(page.locator('html')).toHaveAttribute('data-ui-still', '');
  await page.getByRole('link', { name: '主题预览' }).click();
  await expect(page.getByRole('navigation', { name: '主导航' }).locator('..')).toHaveCSS('backdrop-filter', 'none');
  await expect(page.getByRole('img', { name: '示例上传和下载曲线' })).toBeVisible();
  await expect(page.getByText('页面末项', { exact: true })).toBeAttached();
});

test('shows configuration extension editors, DNS controls, and backup preview dismissal', async ({ page }) => {
  await page.goto('/profiles/local/extend');
  await page.getByRole('link', { name: '策略组', exact: true }).click();
  await page.getByRole('button', { name: '更多操作，代理选择' }).click();
  await page.getByRole('button', { name: '编辑成员' }).click();
  await expect(page.getByRole('dialog', { name: '选择成员' }).getByRole('switch', { name: '选择本地代理' })).toBeChecked();
  await page.keyboard.press('Escape');
  await page.getByRole('link', { name: '配置扩展', exact: true }).click();
  await page.getByRole('link', { name: 'DNS 覆写', exact: true }).click();
  await expect(page.getByRole('switch', { name: '启用 DNS' })).toBeChecked();
  await expect(page.getByRole('textbox', { name: '备用域名服务器', exact: true })).toBeAttached();
  await page.getByRole('link', { name: '配置扩展', exact: true }).click();
  await page.getByRole('link', { name: '配置详情', exact: true }).click();
  await page.getByRole('link', { name: '配置', exact: true }).click();
  await tab(page, '设置').click();
  await page.getByRole('link', { name: '备份与恢复', exact: true }).click();
  await page.getByRole('link', { name: /^本地备份/ }).click();
  await page.getByRole('button', { name: '从备份恢复', exact: true }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByRole('button', { name: /^损坏示例/ }).click();
  await expect(dialog.getByRole('button', { name: '确认恢复' })).toBeDisabled();
  await dialog.getByRole('button', { name: '更换备份' }).click();
  await dialog.getByRole('button', { name: /^FlClash-2026-12-01/ }).click();
  await expect(dialog.getByLabel('恢复范围')).toBeVisible();
  await dialog.getByRole('button', { name: '取消', exact: true }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByRole('heading', { name: '本地备份', exact: true })).toBeVisible();
});
