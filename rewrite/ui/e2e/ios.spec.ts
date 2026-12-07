import { expect, test, type Page } from '@playwright/test';
import { join } from 'node:path';

const primaryId = '9007199254740995';
const secondaryId = '9007199254740993';

async function capture(page: Page, filename: string) {
  const directory = process.env.FLCLASH_E2E_SCREENSHOTS;
  if (directory) await page.screenshot({ path: join(directory, filename) });
}

async function openProfileEditor(page: Page) {
  await page.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('dialog').getByRole('button', { name: '编辑', exact: true }).click();
}

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
});

test('uses a top dock and two dashboard columns on desktop and a bottom dock on phones', async ({ page }) => {
  await page.setViewportSize({ width: 1040, height: 720 });
  await page.emulateMedia({ colorScheme: 'light' });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Emulation.setEmulatedMedia', {
    features: [
      { name: 'prefers-color-scheme', value: 'light' },
      { name: 'prefers-reduced-transparency', value: 'no-preference' },
    ],
  });
  await page.goto('/home?fixture=connected');

  const heading = page.getByRole('heading', { name: '连接摘要', level: 1, exact: true });
  const main = page.getByRole('main');
  const navigation = page.getByRole('navigation', { name: '主导航' });
  const tabs = navigation.getByRole('link');
  const expected = ['仪表盘', '代理', '配置', '设置'];
  await expect(heading).toBeVisible();
  await expect(tabs).toHaveText(expected);
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(243, 243, 243)');
  await expect(navigation.locator('..')).toHaveCSS('backdrop-filter', 'blur(14px) saturate(1.1)');
  await expect(navigation).toBeInViewport();
  const dock = await navigation.boundingBox();
  const title = await heading.boundingBox();
  const traffic = await page.getByRole('region', { name: '网络流量' }).boundingBox();
  const outbound = await page.getByRole('region', { name: '出站', exact: true }).boundingBox();
  if (!dock || !title || !traffic || !outbound) throw new Error('Desktop navigation and dashboard must be visible');
  expect(dock.y + dock.height).toBeLessThan(title.y);
  expect(traffic.width + outbound.width).toBeGreaterThan(720);
  expect(traffic.y).toBe(outbound.y);
  expect(traffic.x + traffic.width).toBeLessThan(outbound.x);
  await cdp.send('Emulation.setEmulatedMedia', {
    features: [{ name: 'prefers-reduced-transparency', value: 'reduce' }],
  });
  await expect(navigation.locator('..')).toHaveCSS('backdrop-filter', 'none');
  await cdp.detach();

  await navigation.getByRole('link', { name: '代理', exact: true }).click();
  const groups = page.getByRole('group', { name: '策略组' });
  const firstNode = page.getByRole('button', { name: /^香港 01/ });
  await expect(firstNode).toBeVisible();
  const groupBox = await groups.boundingBox();
  const nodeBox = await firstNode.boundingBox();
  if (!groupBox || !nodeBox) throw new Error('The desktop proxy page must show both panes');
  expect(groupBox.x + groupBox.width).toBeLessThan(nodeBox.x);

  await page.setViewportSize({ width: 320, height: 640 });
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.addStyleTag({ content: 'html { font-size: 200%; }' });
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(26, 26, 26)');
  await expect(navigation).toBeInViewport();
  const phoneDock = await navigation.boundingBox();
  expect(phoneDock?.y).toBeGreaterThan(520);
  await expect(tabs).toHaveText(expected);
  for (const tab of await tabs.all()) {
    const box = await tab.boundingBox();
    if (!box) throw new Error('Each tab must have a visible hit area');
    expect(box.width).toBeGreaterThanOrEqual(44);
    expect(box.height).toBeGreaterThanOrEqual(44);
    await tab.click();
    await expect(tab).toHaveAttribute('aria-current', 'page');
    expect(await main.evaluate((element) => element.scrollWidth - element.clientWidth)).toBeLessThanOrEqual(1);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(320);
  }
});

test('tests and selects nodes within the chosen source even when group names match', async ({ page }) => {
  await page.setViewportSize({ width: 440, height: 956 });
  await page.goto('/home?fixture=connected');
  await page.getByRole('link', { name: '代理', exact: true }).click();
  const primary = page.getByRole('button', { name: /^(?=.*自动选择)(?=.*青屿网络)/ });
  const secondary = page.getByRole('button', { name: /^(?=.*自动选择)(?=.*星河网络)/ });
  const hongKong = page.getByRole('button', { name: /^香港 01/ });
  await primary.click();
  await expect(hongKong).toHaveAttribute('aria-pressed', 'true');
  const firstCard = await hongKong.boundingBox();
  const secondCard = await page.getByRole('button', { name: /^香港 02/ }).boundingBox();
  expect(firstCard).not.toBeNull();
  expect(secondCard?.y).toBe(firstCard?.y);
  expect(secondCard?.x).toBeGreaterThan((firstCard?.x ?? 0) + (firstCard?.width ?? 0));
  const unknownDelay = page.getByRole('button', { name: /^香港 04/ });
  await expect(unknownDelay.getByText('—', { exact: true })).toBeVisible();
  await expect(page.getByText('32 ms', { exact: true })).toHaveCSS('font-variant-numeric', 'tabular-nums');
  await capture(page, 'ios-proxies-440x956.png');

  await page.getByRole('button', { name: '搜索节点' }).click();
  const search = page.getByRole('searchbox', { name: '搜索节点' });
  await search.fill(' 04 ');
  await expect(unknownDelay).toBeVisible();
  await expect(hongKong).toHaveCount(0);
  await search.fill('no such node');
  await expect(page.getByText('没有匹配的节点。')).toBeVisible();
  await page.getByRole('button', { name: '关闭节点搜索' }).click();
  await expect(hongKong).toHaveAttribute('aria-pressed', 'true');

  const testGroup = page.getByRole('button', { name: '一键测速' });
  const root = page.locator('html');
  await testGroup.click();
  await expect(root).toHaveAttribute('data-runtime-command', 'testDelay');
  await expect(root).toHaveAttribute('data-runtime-source', primaryId);
  const next = page.getByRole('button', { name: /^香港 02/ });
  await expect(next.getByText('160 ms', { exact: true })).toBeVisible();
  await next.click();
  await expect(root).toHaveAttribute('data-runtime-command', 'selectNode');
  await expect(root).toHaveAttribute('data-runtime-source', primaryId);
  await expect(next).toHaveAttribute('aria-pressed', 'true');
  await expect(hongKong).toHaveAttribute('aria-pressed', 'false');

  await secondary.click();
  await expect(page.getByRole('button', { name: /^东京 02/ })).toBeVisible();
  await expect(hongKong).toHaveCount(0);
  await testGroup.click();
  await expect(root).toHaveAttribute('data-runtime-source', secondaryId);
  await expect(page.getByText('63 ms', { exact: true })).toBeVisible();
});

test('persists node display preferences and locates the actual selection at 390px', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto('/nodes?fixture=nodeDisplay');
  await page.getByRole('button', { name: '代理显示设置' }).click();
  const options = page.getByRole('dialog', { name: '代理显示设置' });
  await options.getByLabel('布局').selectOption('expanded');
  await options.getByLabel('排序').selectOption('delay');
  await options.getByLabel('卡片尺寸').selectOption('compact');
  await options.getByRole('switch', { name: '隐藏无测速结果的节点' }).check();
  await options.getByRole('button', { name: '保存' }).click();

  const mainGroup = page.getByRole('region', { name: '自动选择 · 青屿网络' });
  const secondGroup = page.getByRole('region', { name: '自动选择 · 星河网络' });
  await expect(mainGroup.locator('.node-name-text')).toHaveText(['香港 03', '香港 02', '香港 01']);
  await expect(secondGroup.getByRole('button', { name: /^东京 02/ })).toBeVisible();
  await capture(page, 'proxies-expanded-390x844.png');

  const source = page.getByRole('combobox', { name: '配置来源' });
  await source.selectOption({ label: '星河网络' });
  await expect(mainGroup).toHaveCount(0);
  await expect(secondGroup).toBeVisible();
  await source.selectOption({ label: '全部配置' });
  await page.getByRole('button', { name: '搜索节点' }).click();
  const search = page.getByRole('searchbox', { name: '搜索节点' });
  await search.fill('香港 03');
  const selected = mainGroup.getByRole('button', { name: /^香港 01/ });
  await expect(selected).toHaveCount(0);
  await page.getByRole('button', { name: '定位已选节点' }).click();
  await expect(search).toHaveValue('');
  await expect(selected).toBeFocused();
  await expect(selected).toHaveAttribute('aria-pressed', 'true');

  await page.getByRole('button', { name: '代理显示设置' }).click();
  await options.getByLabel('布局').selectOption('list');
  await options.getByRole('button', { name: '取消' }).click();
  await expect(mainGroup).toBeVisible();
  await page.reload();
  await expect(mainGroup.locator('.node-name-text')).toHaveText(['香港 03', '香港 02', '香港 01']);
  await secondGroup.getByRole('button', { name: '测速自动选择 · 星河网络' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-runtime-source', secondaryId);
  await expect(secondGroup.getByText('63 ms', { exact: true })).toBeVisible();
});

test.describe('node shortcuts', () => {
  test.use({ hasTouch: true });

  test('uses the same contextual sheet for mouse right-click and touch long press', async ({ page }) => {
    await page.setViewportSize({ width: 440, height: 956 });
    await page.goto('/nodes?fixture=connected');
    await page.getByRole('button', { name: /^(?=.*自动选择)(?=.*青屿网络)/ }).click();
    const node = page.getByRole('button', { name: /^香港 02/ });
    const sheet = page.getByRole('dialog', { name: '香港 02' });
    await node.click({ button: 'right' });
    await expect(sheet.getByRole('button', { name: '测速', exact: true })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(sheet).toHaveCount(0);

    const target = await node.boundingBox();
    if (!target) throw new Error('The node must be visible for a touch action');
    const session = await page.context().newCDPSession(page);
    try {
      await session.send('Input.dispatchTouchEvent', {
        type: 'touchStart',
        touchPoints: [{ x: target.x + target.width / 2, y: target.y + target.height / 2 }],
      });
      await expect(sheet.getByRole('button', { name: '测速', exact: true })).toBeVisible();
    } finally {
      await session.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
      await session.detach();
    }
    await expect(sheet).toBeVisible();
    await sheet.getByRole('button', { name: '测速', exact: true }).click();
    await expect(page.locator('html')).toHaveAttribute('data-runtime-target', '香港 02');
    await page.keyboard.press('Escape');
    await expect(node).toHaveAttribute('aria-pressed', 'false');
  });
});

test('requests a mode change through the host and confirms a TUN reconnect separately', async ({ page }) => {
  await page.goto('/home?fixture=reconnect');
  const globalMode = page.getByRole('button', { name: '全局', exact: true });
  const root = page.locator('html');
  await globalMode.click();
  await expect(root).toHaveAttribute('data-runtime-command', 'setMode');
  await expect(globalMode).toHaveAttribute('aria-pressed', 'true');

  const takeover = page.getByRole('button', { name: /流量接管/ });
  const tun = page.getByRole('switch', { name: '虚拟网卡（TUN）' });
  await expect(tun).toHaveCount(0);
  await takeover.click();
  await expect(tun).toBeChecked();
  await tun.click();
  await expect(root).toHaveAttribute('data-settings-command', 'save');
  const reconnect = page.getByRole('dialog', { name: '重新连接' });
  await reconnect.getByRole('button', { name: '稍后' }).click();
  await page.keyboard.press('Escape');
  await expect(takeover).toBeFocused();
  await page.getByRole('link', { name: '设置', exact: true }).click();
  await page.getByRole('link', { name: '仪表盘', exact: true }).click();
  await takeover.click();
  await expect(tun).not.toBeChecked();
  await page.getByRole('button', { name: '重新连接', exact: true }).click();
  await reconnect.getByRole('button', { name: '重新连接', exact: true }).click();
  await expect(root).toHaveAttribute('data-settings-command', 'confirmReconnect');
  await expect(reconnect).toHaveCount(0);
  await expect(tun).not.toBeChecked();
});

test('makes a configuration primary and applies it from its own card', async ({ page }) => {
  await page.setViewportSize({ width: 440, height: 956 });
  await page.goto('/home?fixture=start');
  await page.getByRole('link', { name: '当前订阅，青屿网络' }).click();
  const secondary = page.getByRole('article').filter({ hasText: '星河网络' });
  await secondary.getByRole('button', { name: '更多操作，星河网络' }).click();
  await page.getByRole('dialog').getByRole('button', { name: '设为主配置' }).click();
  const root = page.locator('html');
  await expect(root).toHaveAttribute('data-profile-command', 'setEnabled');
  await expect(root).toHaveAttribute('data-profile-target', secondaryId);
  await expect(secondary.getByRole('switch')).toBeChecked();
  await secondary.getByRole('button', { name: '应用配置' }).click();
  await expect(root).toHaveAttribute('data-profile-command', 'apply');
  await expect(secondary.getByRole('status')).toHaveText('配置将在下次连接时使用');
  await page.getByRole('navigation').getByRole('link', { name: '仪表盘', exact: true }).click();
  await expect(page.getByRole('link', { name: '当前订阅，星河网络' })).toBeVisible();
});

test('shows a saved selection while stopped and clears it when applied', async ({ page }) => {
  await page.goto('/home?fixture=start');
  const pending = page.getByText('配置已保存，待应用', { exact: true });
  await expect(pending).toHaveCount(0);
  await page.getByRole('link', { name: '当前订阅，青屿网络' }).click();
  const enabled = page.getByRole('switch', { name: '启用青屿网络' });
  await expect(enabled).toBeChecked();
  await enabled.uncheck();
  await expect(enabled).not.toBeChecked();
  await page.getByRole('navigation').getByRole('link', { name: '仪表盘', exact: true }).click();
  await expect(pending).toBeVisible();
  await page.getByRole('navigation').getByRole('link', { name: '配置', exact: true }).click();
  await enabled.check();
  await expect(enabled).toBeChecked();
  const secondary = page.getByRole('article').filter({ hasText: '星河网络' });
  await expect(secondary.getByText('主配置')).toBeVisible();
  await secondary.getByRole('button', { name: '应用配置' }).click();
  await expect(secondary.getByRole('status')).toHaveText('配置将在下次连接时使用');
  await expect(secondary.getByRole('button', { name: '应用配置' })).toHaveCount(0);
  await page.getByRole('navigation').getByRole('link', { name: '仪表盘', exact: true }).click();
  await expect(pending).toHaveCount(0);
});

test('shows server-reported subscription usage and retains it after a network error', async ({ page }) => {
  await page.clock.setFixedTime(new Date('2026-12-02T00:00:00Z'));
  await page.goto('/profiles?fixture=subscriptionUsage');
  const subscribed = page.getByRole('article').filter({ hasText: '青屿网络' });
  await expect(subscribed.getByText('5 GB / 10 GB')).toBeVisible();
  await expect(subscribed.getByRole('meter', { name: '流量用量' })).toHaveAttribute('aria-valuenow', '50');
  await expect(subscribed.locator('time')).toHaveAttribute('datetime', '2026-12-01T00:00:00.000Z');
  await expect(subscribed.getByText('已到期')).toBeVisible();
  await expect(page.getByRole('article').filter({ hasText: '星河网络' }).getByRole('meter')).toHaveCount(0);
  await subscribed.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('dialog').getByRole('button', { name: '更新', exact: true }).click();
  await expect(subscribed.getByRole('alert')).toHaveText('订阅已到期，续费后可重新更新。');
  await subscribed.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('dialog').getByRole('button', { name: '更新', exact: true }).click();
  await expect(subscribed.getByRole('alert')).toHaveText('网络或宿主暂不可用');
  await expect(subscribed.getByText('5 GB / 10 GB')).toBeVisible();
});

test('saves automatic update preferences per remote subscription and keeps manual updates available', async ({ page }) => {
  await page.goto('/profiles?fixture=subscriptionSchedule');
  const open = async () => {
    await page.getByRole('button', { name: '更多操作，青屿网络' }).click();
    await page.getByRole('button', { name: '自动更新设置' }).click();
    return page.getByRole('dialog', { name: '自动更新设置' });
  };
  let form = await open();
  await expect(form.getByRole('switch', { name: '自动更新' })).toBeChecked();
  const minutes = () => form.getByRole('textbox', { name: '更新间隔（分钟）' });
  await expect(minutes()).toHaveValue('1440');
  await minutes().fill('45');
  await form.getByRole('button', { name: '取消' }).click();
  form = await open();
  await expect(minutes()).toHaveValue('1440');
  await form.getByRole('switch', { name: '自动更新' }).click();
  await form.getByRole('button', { name: '保存' }).click();
  await expect(form).toHaveCount(0);

  form = await open();
  await expect(form.getByRole('switch', { name: '自动更新' })).not.toBeChecked();
  await form.getByRole('switch', { name: '自动更新' }).click();
  await minutes().fill('0');
  await form.getByRole('button', { name: '保存' }).click();
  await expect(form.getByRole('alert')).toContainText('请输入大于 0 的整数分钟');
  await minutes().fill('45');
  await form.getByRole('button', { name: '保存' }).click();
  await expect(form).toHaveCount(0);
  form = await open();
  await expect(minutes()).toHaveValue('45');
  await form.getByRole('button', { name: '取消' }).click();
  await page.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('dialog').getByRole('button', { name: '更新', exact: true }).click();
  await expect(page.getByRole('status').filter({ hasText: '已更新' })).toBeVisible();

  await page.getByRole('button', { name: '更多操作，星河网络' }).click();
  await expect(page.getByRole('button', { name: '自动更新设置' })).toHaveCount(0);
});

test('edits proxy groups and members without losing related YAML or leaving references broken', async ({ page }) => {
  await page.goto('/profiles?fixture=profileGroups');
  await page.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('button', { name: '编辑代理组' }).click();
  const editor = page.getByRole('dialog', { name: '编辑代理组' });
  await editor.getByRole('button', { name: 'Office', exact: true }).click();
  await editor.getByRole('combobox', { name: '添加成员' }).selectOption('Secondary');
  const save = editor.getByRole('button', { name: '保存代理组' });
  await save.click();
  await expect(editor.getByRole('alert')).toContainText('循环引用');
  await editor.getByRole('button', { name: '移除 Secondary' }).click();
  await editor.getByRole('textbox', { name: '代理组名称' }).fill('Work');
  await editor.getByRole('combobox', { name: '添加成员' }).selectOption('QA-Node');
  await editor.getByRole('button', { name: '上移 QA-Node' }).click();
  await save.click();
  await expect(editor).toHaveCount(0);
  await openProfileEditor(page);
  const yaml = page.getByRole('dialog', { name: '编辑订阅' }).locator('textarea[name=content]');
  await expect(yaml).toHaveValue(/# keep this comment[\s\S]*hidden: true[\s\S]*QA-Node[\s\S]*DIRECT[\s\S]*MATCH,Work/);
  await expect(yaml).toHaveValue(/name: Secondary[\s\S]*Work/);
});

test('validates and reorders draft routing rules while preserving the rest of the source', async ({ page }) => {
  await page.goto('/profiles?fixture=profileGroups');
  await page.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('button', { name: '编辑规则', exact: true }).click();
  const editor = page.getByRole('dialog', { name: '编辑规则' });
  const save = editor.getByRole('button', { name: '保存规则' });
  await editor.getByRole('button', { name: '新增规则' }).click();
  await save.click();
  await expect(editor.getByRole('alert')).toContainText('第 2 条规则');
  await editor.getByRole('textbox', { name: '匹配内容' }).fill('example.test');
  await editor.getByRole('combobox', { name: '出站' }).selectOption('Office');
  await editor.getByRole('button', { name: '上移第 2 条规则' }).click();
  await save.click();
  await expect(editor).toHaveCount(0);

  await openProfileEditor(page);
  const yaml = page.getByRole('dialog', { name: '编辑订阅' }).locator('textarea[name=content]');
  await expect(yaml).toHaveValue(/# keep this comment[\s\S]*hidden: true[\s\S]*DOMAIN,example.test,Office[\s\S]*DOMAIN,existing.test,Secondary # retained rule detail[\s\S]*MATCH,Office/);
});

test('creates a named sub-rule and updates its references without allowing a cycle or a dangling reference', async ({ page }) => {
  await page.goto('/profiles?fixture=profileSubRules');
  const openSubRules = async () => {
    await page.getByRole('button', { name: '更多操作，青屿网络' }).click();
    await page.getByRole('button', { name: '编辑子规则' }).click();
    return page.getByRole('dialog', { name: '编辑子规则' });
  };
  let editor = await openSubRules();
  await editor.getByRole('button', { name: 'Inner', exact: true }).click();
  await editor.getByRole('button', { name: '删除子规则' }).click();
  await expect(editor.getByRole('alert')).toContainText('Outer');
  await editor.getByRole('button', { name: '新增规则' }).click();
  await editor.getByRole('combobox', { name: '规则类型' }).selectOption('SUB-RULE');
  await editor.getByRole('combobox', { name: '子规则', exact: true }).selectOption('Outer');
  await editor.getByRole('button', { name: '保存子规则' }).click();
  await expect(editor.getByRole('alert')).toContainText('不能循环引用');
  await editor.getByRole('button', { name: '删除规则', exact: true }).click();
  await editor.getByRole('textbox', { name: '子规则名称' }).fill('Renamed');
  await editor.getByRole('button', { name: '保存子规则' }).click();
  await expect(editor).toHaveCount(0);

  editor = await openSubRules();
  await editor.getByRole('button', { name: '新增子规则' }).click();
  await editor.getByRole('textbox', { name: '子规则名称' }).fill('Extra');
  await editor.getByRole('button', { name: '新增规则' }).click();
  await editor.getByRole('combobox', { name: '规则类型' }).selectOption('SUB-RULE');
  await editor.getByRole('combobox', { name: '子规则', exact: true }).selectOption('Renamed');
  await editor.getByRole('button', { name: '保存子规则' }).click();
  await expect(editor).toHaveCount(0);

  await openProfileEditor(page);
  const yaml = page.getByRole('dialog', { name: '编辑订阅' }).locator('textarea[name=content]');
  await expect(yaml).toHaveValue(/# keep this comment[\s\S]*Renamed:\n    # keep the comment on the block[\s\S]*Outer:\n    - SUB-RULE,Renamed[\s\S]*Extra:\n    - SUB-RULE,Renamed[\s\S]*^rules:\n  - SUB-RULE,Renamed/m);
  await page.getByRole('dialog', { name: '编辑订阅' }).getByRole('button', { name: '关闭' }).click();

  editor = await openSubRules();
  await editor.getByRole('button', { name: 'Extra', exact: true }).click();
  await editor.getByRole('button', { name: '删除子规则' }).click();
  await expect(editor).toHaveCount(0);
  editor = await openSubRules();
  await expect(editor.getByRole('button', { name: 'Renamed', exact: true })).toBeVisible();
  await expect(editor.getByRole('button', { name: 'Extra', exact: true })).toHaveCount(0);
});

test('edits rule providers and preserves rule and DNS references across a rename', async ({ page }) => {
  await page.goto('/profiles?fixture=profileRuleProviders');
  const openProviders = async () => {
    await page.getByRole('button', { name: '更多操作，青屿网络' }).click();
    await page.getByRole('button', { name: '编辑规则提供者' }).click();
    return page.getByRole('dialog', { name: '编辑规则提供者' });
  };
  let editor = await openProviders();
  await editor.getByRole('button', { name: 'News', exact: true }).click();
  await editor.getByRole('button', { name: '删除规则提供者', exact: true }).click();
  await editor.getByRole('button', { name: '确认删除规则提供者' }).click();
  await expect(editor.getByRole('alert')).toContainText('仍在引用');
  await editor.getByRole('textbox', { name: '规则提供者名称' }).fill('Local');
  await editor.getByRole('textbox', { name: '规则内容（每行一条）' }).fill('news.test\nmore.test');
  await editor.getByRole('button', { name: '保存规则提供者' }).click();
  await expect(editor).toHaveCount(0);

  editor = await openProviders();
  await editor.getByRole('button', { name: 'Feed', exact: true }).click();
  await editor.getByRole('textbox', { name: '规则地址' }).fill('ftp://example.test/file');
  await editor.getByRole('button', { name: '保存规则提供者' }).click();
  await expect(editor.getByRole('alert')).toContainText('HTTP');
  await editor.getByRole('textbox', { name: '规则地址' }).fill('https://example.test/updated');
  await editor.getByRole('textbox', { name: '更新间隔（秒，0 表示关闭）' }).fill('120');
  await editor.getByRole('button', { name: '保存规则提供者' }).click();
  await expect(editor).toHaveCount(0);

  editor = await openProviders();
  await editor.getByRole('button', { name: '新增规则提供者' }).click();
  await editor.getByRole('textbox', { name: '规则提供者名称' }).fill('FromFile');
  await editor.getByRole('combobox', { name: '来源类型' }).selectOption('file');
  await editor.getByRole('button', { name: '保存规则提供者' }).click();
  await expect(editor).toHaveCount(0);

  await openProfileEditor(page);
  const yaml = page.getByRole('dialog', { name: '编辑订阅' }).locator('textarea[name=content]');
  await expect(yaml).toHaveValue(/Local:[\s\S]*news.test # retain this item comment[\s\S]*more.test/);
  await expect(yaml).toHaveValue(/Feed:[\s\S]*https:\/\/example.test\/updated[\s\S]*interval: 120[\s\S]*User-Agent/);
  await expect(yaml).toHaveValue(/FromFile:\n    type: file\n    behavior: ipcidr\n    format: text\n    path: \.\/rules.txt/);
  await expect(yaml).toHaveValue(/RULE-SET,Local,REJECT[\s\S]*\(RULE-SET,Local\)[\s\S]*RULE-SET,Local,DIRECT[\s\S]*rule-set:Local:[\s\S]*fake-ip-filter: \[ rule-set:Local \]/);
});

test('opens a read-only generated configuration preview from the subscription menu', async ({ page }) => {
  await page.goto('/profiles?fixture=connected');
  await page.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('button', { name: '运行配置预览' }).click();
  const preview = page.getByRole('dialog', { name: '运行配置预览' });
  const yaml = preview.getByRole('textbox', { name: '生成后的配置' });
  await expect(yaml).toHaveAttribute('readonly', '');
  await expect(yaml).toHaveValue('mode: rule\n');
  await expect(preview.getByText('青屿网络', { exact: true })).toBeVisible();
  await expect(page.locator('html')).not.toHaveAttribute('data-profile-command');
  await preview.getByRole('button', { name: '关闭' }).click();
  await expect(preview).toHaveCount(0);
});

test('refreshes and edits a single subscription while preserving the current source identity', async ({ page }) => {
  await page.setViewportSize({ width: 440, height: 956 });
  await page.goto('/home?fixture=connected');
  await page.getByRole('link', { name: '配置', exact: true }).click();
  const card = page.getByRole('article').filter({ hasText: '青屿网络' });
  const root = page.locator('html');
  await expect(card.getByText('当前使用', { exact: true })).toBeVisible();
  await capture(page, 'ios-profiles-440x956.png');
  await expect(card.getByRole('button', { name: /^(更新|编辑)$/ })).toHaveCount(0);
  await card.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('dialog').getByRole('button', { name: '更新', exact: true }).click();
  await expect(root).toHaveAttribute('data-profile-command', 'refresh');
  await expect(root).toHaveAttribute('data-profile-target', primaryId);

  await openProfileEditor(page);
  const edit = page.getByRole('dialog', { name: /^编辑/ });
  await edit.getByRole('textbox', { name: /名称/ }).fill('青屿网络 · 已编辑');
  await edit.getByRole('button', { name: /^保存/ }).click();
  await expect(root).toHaveAttribute('data-profile-command', 'saveDraft');
  await expect(root).toHaveAttribute('data-profile-target', primaryId);
  const updated = page.getByRole('article').filter({ hasText: '青屿网络 · 已编辑' });
  await expect(updated.getByText('当前使用', { exact: true })).toBeVisible();
});

test('keeps advanced settings and the real records view accessible from the settings tab', async ({ page }) => {
  await page.setViewportSize({ width: 440, height: 956 });
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.goto('/home?fixture=connected');
  await page.getByRole('link', { name: '设置', exact: true }).click();
  await expect(page.getByRole('heading', { name: '连接与代理', exact: true })).toBeVisible();
  await expect(page.getByRole('heading', { name: '分流与规则', exact: true })).toBeVisible();
  await expect(page.getByRole('heading', { name: '日志与诊断', exact: true })).toBeVisible();
  await capture(page, 'ios-settings-440x956-dark.png');
  await page.getByRole('link', { name: /连接记录|^记录$/ }).click();
  await expect(page).toHaveURL(/\/records$/);
  await expect(page.getByRole('navigation', { name: '主导航' }).getByRole('link', { name: '设置' }))
    .toHaveAttribute('aria-current', 'page');
});

test('uses the current UTF-16 draft for bracket navigation and saves through the existing editor', async ({ page }) => {
  await page.goto('/profiles?fixture=editorPending');
  const root = page.locator('html');
  await openProfileEditor(page);
  const edit = page.getByRole('dialog', { name: '编辑订阅' });
  const content = edit.getByRole('textbox', { name: '配置内容' });
  const jump = edit.getByRole('button', { name: '跳转到匹配括号' });
  const worker = page.waitForEvent('worker');
  await content.fill('\uFEFF# 😃\r\nmode: rule\r\nname: [old]');
  expect((await worker).url()).toContain('profile-edit.worker');
  await content.evaluate((element) => {
    if (!(element instanceof HTMLTextAreaElement)) throw new Error('Expected an editor');
    const offset = element.value.indexOf('[');
    element.setSelectionRange(offset, offset);
  });
  await jump.click();
  await expect(root).toHaveAttribute('data-pending-editor', /.+/);
  const oldEditor = await root.getAttribute('data-pending-editor');
  if (!oldEditor) throw new Error('Expected an in-flight query');

  const latest = '\uFEFF# 😁\nmode: rule\nname: [new, [nested]]';
  await content.fill(latest);
  await content.evaluate((element) => {
    if (!(element instanceof HTMLTextAreaElement)) throw new Error('Expected an editor');
    const offset = element.value.indexOf('[');
    element.setSelectionRange(offset, offset);
  });
  await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:editor')));
  await expect(root).toHaveAttribute('data-returned-editor', oldEditor);
  await expect.poll(() => content.evaluate((element) =>
    element instanceof HTMLTextAreaElement && element.selectionEnd,
  )).toBe(latest.indexOf('['));
  await jump.click();
  await expect(content).toBeFocused();
  await expect.poll(() => content.evaluate((element) =>
    element instanceof HTMLTextAreaElement && [element.selectionStart, element.selectionEnd],
  )).toEqual([latest.lastIndexOf(']'), latest.lastIndexOf(']') + 1]);
  await expect(content).toHaveValue(latest);
  await edit.getByRole('button', { name: '保存', exact: true }).click();
  await expect(edit).toHaveCount(0);
  await expect(root).toHaveAttribute('data-released-editor', oldEditor);
  await expect(root).toHaveAttribute('data-profile-command', 'saveDraft');

  await openProfileEditor(page);
  await expect(content).toHaveValue(latest);
  await expect(jump).toBeEnabled();
  await edit.getByRole('button', { name: '关闭' }).click();
  await expect(root).not.toHaveAttribute('data-released-editor', oldEditor);
});

test('saves a draft on a WebView without the editor worker or native scalar normalization', async ({ page }) => {
  await page.addInitScript(() => {
    Reflect.deleteProperty(String.prototype, 'toWellFormed');
    Reflect.deleteProperty(window, 'Worker');
  });
  await page.goto('/profiles?fixture=connected');
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  await openProfileEditor(page);
  const content = dialog.getByRole('textbox', { name: '配置内容' });
  await expect(content).toBeVisible();
  await content.evaluate((element) => {
    if (!(element instanceof HTMLTextAreaElement)) throw new Error('Expected an editor');
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
    setter?.call(element, '\uFEFFmode: rule\n# \uD800😃');
    element.dispatchEvent(new Event('input', { bubbles: true }));
  });
  await dialog.getByRole('button', { name: '保存', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await openProfileEditor(page);
  await expect(content).toHaveValue('\uFEFFmode: rule\n# \uFFFD😃');
});

test('matches current textarea text when changes arrive without an input event', async ({ page }) => {
  await page.goto('/profiles?fixture=editorPending');
  await openProfileEditor(page);
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  const editor = dialog.getByRole('textbox', { name: '配置内容' });
  const jump = dialog.getByRole('button', { name: '跳转到匹配括号' });
  const root = page.locator('html');
  await expect(jump).toBeEnabled();
  const text = '# 😃\nmode: rule\nname: [updated]';
  const latest = text.replace('updated]', 'update]d');
  const caret = text.indexOf('[');
  const setText = (value: string) => editor.evaluate((element, { value, caret }) => {
    if (!(element instanceof HTMLTextAreaElement)) throw new Error('Expected an editor');
    element.value = value;
    element.setSelectionRange(caret, caret);
  }, { value, caret });
  const selection = () => editor.evaluate((element) =>
    element instanceof HTMLTextAreaElement && [element.selectionStart, element.selectionEnd],
  );
  await setText(text);
  await jump.click();
  await expect(root).toHaveAttribute('data-pending-editor', /.+/);
  await setText(latest);
  await page.evaluate(async () => {
    window.dispatchEvent(new Event('flclash:e2e:editor'));
    await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  });
  await expect(root).toHaveAttribute('data-returned-editor', /.+/);
  expect(await selection()).toEqual([caret, caret]);

  await jump.click();
  await expect.poll(selection).toEqual([latest.indexOf(']'), latest.indexOf(']') + 1]);
});

test('previews a script result in the editor and saves only after confirmation', async ({ page }) => {
  await page.goto('/profiles?fixture=scriptPreview');
  await openProfileEditor(page);
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  const editor = dialog.getByRole('textbox', { name: '配置内容' });
  const run = dialog.getByRole('button', { name: '运行 JavaScript' });
  await editor.fill('bad input');
  await run.click();
  await expect(dialog.getByRole('alert')).toHaveText('脚本结果未通过配置验证');
  await expect(editor).toHaveValue('bad input');
  await editor.fill('mode: rule\n');
  await run.click();
  await expect(editor).toHaveValue('mode: direct\n');
  await expect(dialog.getByRole('status')).toHaveText('脚本结果已载入，请检查后保存草稿');
  await dialog.getByRole('button', { name: '关闭' }).click();
  await openProfileEditor(page);
  await expect(editor).toHaveValue('mode: rule\n');
  await run.click();
  await expect(editor).toHaveValue('mode: direct\n');
  await dialog.getByRole('button', { name: '保存', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await openProfileEditor(page);
  await expect(editor).toHaveValue('mode: direct\n');
});

test('keeps a newer textarea edit when an earlier script preview completes', async ({ page }) => {
  await page.goto('/profiles?fixture=scriptPending');
  await openProfileEditor(page);
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  const editor = dialog.getByRole('textbox', { name: '配置内容' });
  await dialog.getByRole('button', { name: '运行 JavaScript' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-script-preview', 'pending');
  await editor.fill('mode: global\n');
  await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:script')));
  await expect(dialog.getByRole('button', { name: '运行 JavaScript' })).toBeEnabled();
  await expect(editor).toHaveValue('mode: global\n');
  await expect(dialog.getByText('脚本结果已载入，请检查后保存草稿')).toHaveCount(0);
});

test('saves a selected JavaScript file and runs the saved script only on request', async ({ page }) => {
  await page.goto('/profiles?fixture=scriptPreview');
  await openProfileEditor(page);
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  const editor = dialog.getByRole('textbox', { name: '配置内容' });
  const runSaved = dialog.getByRole('button', { name: '运行已保存脚本' });
  await expect(runSaved).toHaveCount(0);
  await dialog.getByRole('button', { name: '选择并保存脚本' }).click();
  await expect(runSaved).toBeVisible();
  await expect(editor).toHaveValue('mode: rule\n');
  await dialog.getByRole('button', { name: '关闭' }).click();
  await openProfileEditor(page);
  await expect(editor).toHaveValue('mode: rule\n');
  await runSaved.click();
  await expect(editor).toHaveValue('mode: direct\n');
  await expect(dialog.getByRole('status')).toHaveText('脚本结果已载入，请检查后保存草稿');
  await dialog.getByRole('button', { name: '关闭' }).click();
  await openProfileEditor(page);
  await expect(editor).toHaveValue('mode: rule\n');
});

test('matches a bracket after streaming a large seed and edit through the worker', async ({ page }) => {
  await page.addInitScript(() => {
    const post = Worker.prototype.postMessage;
    const terminate = Worker.prototype.terminate;
    Worker.prototype.postMessage = function (this: Worker, message: unknown) {
      if (message && typeof message === 'object' && 'kind' in message && message.kind === 'chunk'
        && 'text' in message && typeof message.text === 'string') {
        const { dataset } = document.documentElement;
        if (dataset.pauseEditorTransfer) {
          dataset.editorTransferPaused = 'true';
          return;
        }
        dataset.editorChunkCount = String(Number(dataset.editorChunkCount ?? 0) + 1);
        dataset.editorChunkMax = String(Math.max(Number(dataset.editorChunkMax ?? 0), message.text.length));
      }
      post.call(this, message);
    };
    Worker.prototype.terminate = function (this: Worker) {
      document.documentElement.dataset.editorWorkerTerminated = 'true';
      terminate.call(this);
    };
  });
  await page.goto('/profiles?fixture=editorLarge');
  await openProfileEditor(page);
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  const editor = dialog.getByRole('textbox', { name: '配置内容' });
  const jump = dialog.getByRole('button', { name: '跳转到匹配括号' });
  await expect(jump).toBeEnabled();
  const closeBracket = await editor.evaluate((element) => {
    if (!(element instanceof HTMLTextAreaElement)) throw new Error('Expected an editor');
    const text = element.value.replace('😃', '😁').replace('[old]', '[new, [nested]]');
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
    setter?.call(element, text);
    element.dispatchEvent(new Event('input', { bubbles: true }));
    element.setSelectionRange(text.indexOf('['), text.indexOf('['));
    return text.lastIndexOf(']');
  });
  await jump.click();
  await expect.poll(() => editor.evaluate((element) =>
    element instanceof HTMLTextAreaElement && [element.selectionStart, element.selectionEnd],
  )).toEqual([closeBracket, closeBracket + 1]);
  const root = page.locator('html');
  await expect(root).toHaveAttribute('data-editor-chunk-max', String(4 * 1024 * 1024));
  expect(Number(await root.getAttribute('data-editor-chunk-count'))).toBeGreaterThanOrEqual(4);
  await page.evaluate(() => { document.documentElement.dataset.pauseEditorTransfer = 'true'; });
  await editor.press('Space');
  await expect(root).toHaveAttribute('data-editor-transfer-paused', 'true');
  await dialog.getByRole('button', { name: '关闭' }).click();
  await expect(root).toHaveAttribute('data-editor-worker-terminated', 'true');
  await expect(root).toHaveAttribute('data-released-editor', /.+/);
});

test('discards a late native file grant after leaving the import page', async ({ page }) => {
  await page.goto('/profiles/import?fixture=filePending');
  const root = page.locator('html');
  await page.getByRole('button', { name: '选择文件' }).click();
  await expect(root).toHaveAttribute('data-file-picker', 'open');
  await page.getByRole('link', { name: '设置', exact: true }).click();
  await expect(page).toHaveURL(/\/settings$/);
  await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:file')));
  await expect(root).toHaveAttribute('data-file-picker', 'returned');
  await expect(root).not.toHaveAttribute('data-profile-command', /.+/);
});

test('keeps the actual mode and settings after rejected writes', async ({ page }) => {
  await page.goto('/home?fixture=uiErrors');
  await page.getByRole('button', { name: /流量接管/ }).click();
  const tun = page.getByRole('switch', { name: '虚拟网卡（TUN）' });
  await tun.click();
  await expect(page.getByRole('alert')).toHaveText('版本已变化，请重新读取');
  await expect(tun).toBeChecked();
  await page.keyboard.press('Escape');
  await page.getByRole('link', { name: '代理', exact: true }).click();
  await page.getByRole('button', { name: '一键测速' }).click();
  await expect(page.getByRole('alert')).toHaveText('网络或宿主暂不可用');
  await expect(page.getByRole('button', { name: /^香港 01/ })).toHaveAttribute('aria-pressed', 'true');
  await page.getByRole('link', { name: '配置', exact: true }).click();
  const card = page.getByRole('article').filter({ hasText: '青屿网络' });
  await card.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('dialog').getByRole('button', { name: '更新', exact: true }).click();
  await expect(card.getByRole('alert')).toHaveText('网络或宿主暂不可用');
  await expect(card.getByText('当前使用', { exact: true })).toBeVisible();
});

test('selects presets, edits, and resets the subscription User-Agent in connection controls', async ({ page }) => {
  await page.goto('/settings/connection?fixture=connected');
  const field = page.getByRole('textbox', { name: '订阅 User-Agent' });
  const presets = page.getByRole('combobox', { name: 'User-Agent 预设' });
  const save = page.getByRole('button', { name: '保存', exact: true });
  const reset = page.getByRole('button', { name: '恢复默认', exact: true });
  const back = page.getByRole('main').getByRole('link', { name: '设置', exact: true });
  const connection = page.getByRole('link', { name: '连接控制' });
  await expect(field).toHaveValue('FlClashX');
  await expect(presets).toHaveValue('');
  await expect(reset).toBeDisabled();
  await presets.selectOption('clash-verge/v2.4.2');
  await expect(field).toHaveValue('clash-verge/v2.4.2');
  await expect(page.locator('html')).not.toHaveAttribute('data-settings-command', 'save');
  await save.click();
  await expect(save).toBeDisabled();
  await expect(page.locator('html')).toHaveAttribute('data-settings-command', 'save');
  await back.click();
  await connection.click();
  await expect(field).toHaveValue('clash-verge/v2.4.2');
  await presets.selectOption('ClashforWindows/0.19.23');
  await expect(field).toHaveValue('ClashforWindows/0.19.23');
  await save.click();
  await expect(save).toBeDisabled();
  await back.click();
  await connection.click();
  await expect(field).toHaveValue('ClashforWindows/0.19.23');
  await expect(presets).toHaveValue('ClashforWindows/0.19.23');
  await reset.click();
  await expect(field).toHaveValue('FlClashX');
  await expect(presets).toHaveValue('');
  await field.fill('   ');
  await expect(save).toBeDisabled();
  await reset.click();
  await expect(field).toHaveValue('FlClashX');
  await field.fill('Desktop/3.0');
  await save.click();
  await expect(save).toBeDisabled();
  await expect(reset).toBeEnabled();
  await reset.click();
  await expect(field).toHaveValue('FlClashX');
  await expect(reset).toBeDisabled();
});

test('reflects a saved appearance setting and can return to system mode', async ({ page }) => {
  const nav = page.getByRole('navigation', { name: '主导航' });
  await page.emulateMedia({ colorScheme: 'light' });
  await page.goto('/settings/appearance?fixture=connected');
  await page.getByRole('button', { name: '深色', exact: true }).click();
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(26, 26, 26)');
  await nav.getByRole('link', { name: '仪表盘', exact: true }).click();
  await expect(page.getByRole('heading', { name: '连接摘要', exact: true })).toBeVisible();
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(26, 26, 26)');
  await nav.getByRole('link', { name: '设置', exact: true }).click();
  await page.getByRole('link', { name: '外观', exact: true }).click();
  await page.getByRole('button', { name: '跟随系统' }).click();
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(243, 243, 243)');
});

test('checks four pages at phone and desktop widths in both themes and long names at 200% text', async ({ page }) => {
  const tabs = ['仪表盘', '代理', '配置', '设置'];
  const filenames = ['overview', 'proxies', 'profiles', 'settings'];
  const nav = page.getByRole('navigation', { name: '主导航' });
  const main = page.getByRole('main');
  const cdp = await page.context().newCDPSession(page);
  await page.goto('/home?fixture=connected');
  const viewports = [{ width: 390, height: 844 }, { width: 1280, height: 900 }];
  for (const size of viewports) {
    await page.setViewportSize(size);
    for (const color of ['light', 'dark']) {
      await cdp.send('Emulation.setEmulatedMedia', {
        features: [
          { name: 'prefers-color-scheme', value: color },
          { name: 'prefers-reduced-transparency', value: 'no-preference' },
        ],
      });
      for (const [index, label] of tabs.entries()) {
        const tab = nav.getByRole('link', { name: label, exact: true });
        await tab.click();
        await expect(tab).toHaveAttribute('aria-current', 'page');
        const content = [
          page.getByRole('switch', { name: '连接' }),
          page.getByRole('button', { name: /^香港 01/ }),
          page.getByRole('article').filter({ hasText: '青屿网络' }),
          page.getByRole('heading', { name: '日志与诊断' }),
        ][index];
        if (content) await expect(content).toBeVisible();
        if (label === '仪表盘') {
          await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:traffic')));
          await expect(page.getByRole('img', { name: '近期下载与上传速率' })).toBeVisible();
        }
        expect(await main.evaluate((element) => element.scrollWidth)).toBe(size.width);
        const container = await main.locator('.page-width').first().boundingBox();
        if (!container) throw new Error('Each page must have a visible content container');
        expect(container.width).toBe(size.width === 390 ? 390 : 1140);
        expect(Math.abs(container.x - (size.width - container.width) / 2)).toBeLessThanOrEqual(10);
        await expect(nav).toBeInViewport();
        await page.mouse.move(1, 1);
        await capture(page, `ios-${filenames[index]}-${size.width}x${size.height}-${color}.png`);
      }
    }
  }
  await cdp.detach();

  await page.setViewportSize({ width: 320, height: 640 });
  await page.goto('/home?fixture=longLabels');
  await page.addStyleTag({ content: 'html { font-size: 200%; }' });
  const capsule = page.getByRole('link', { name: /^当前订阅，青屿网络LongSubscriptionName/ });
  await expect(capsule).toBeVisible();
  await capsule.click();
  await expect(page.getByRole('heading', { level: 3, name: /^青屿网络LongSubscriptionName/ })).toBeVisible();
  await nav.getByRole('link', { name: '代理', exact: true }).click();
  await expect(page.getByRole('button', { name: /^香港节点LongNodeName/ })).toBeVisible();
  expect(await main.evaluate((element) => element.scrollWidth - element.clientWidth)).toBeLessThanOrEqual(1);
  await nav.getByRole('link', { name: '配置', exact: true }).click();
  await expect(page.getByRole('heading', { level: 3, name: /^青屿网络LongSubscriptionName/ })).toBeVisible();
  expect(await main.evaluate((element) => element.scrollWidth - element.clientWidth)).toBeLessThanOrEqual(1);
});

test('opens the resource editor for the selected subscription and reads back its saved script', async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(window, '__FLCLASH_VIEWER__', { value: 'resource-fixture' }));
  await page.goto('/settings?fixture=profileResources');
  await page.getByRole('link', { name: /^资源/ }).click();
  const profile = page.getByRole('combobox', { name: '所属配置' });
  const editor = page.getByRole('dialog', { name: '编辑订阅' });
  await expect(profile.locator('option:checked')).toHaveText('青屿网络');
  await expect(page.getByText('新闻规则', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: '管理本地规则文件' }).click();
  await expect(editor.getByLabel('本地规则 Provider 名称')).toHaveValue('新闻规则');
  await expect(editor.getByLabel('本地规则 Provider 名称')).toBeFocused();
  await editor.getByRole('button', { name: '关闭', exact: true }).click();

  await profile.selectOption({ label: '星河网络' });
  await expect(page.getByText('新闻规则', { exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: '管理订阅脚本' }).click();
  await expect(editor.getByLabel('名称', { exact: true })).toHaveValue('星河网络');
  await editor.getByRole('button', { name: '选择并保存脚本' }).click();
  await expect(editor.getByText('JavaScript 已保存到此订阅')).toBeVisible();
  await editor.getByRole('button', { name: '关闭', exact: true }).click();
  await expect(page.getByText('已保存 JavaScript', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: '管理订阅脚本' }).click();
  await editor.getByRole('button', { name: '运行已保存脚本' }).click();
  await expect(editor.getByRole('textbox', { name: '配置内容' })).toHaveValue('mode: direct\n');
  await editor.getByRole('button', { name: '关闭', exact: true }).click();
  await profile.selectOption({ label: '青屿网络' });
  await expect(page.getByText('已保存 JavaScript', { exact: true })).toHaveCount(0);
  await expect(page.getByText('新闻规则', { exact: true })).toBeVisible();
});

test('edits mixed port and DNS overrides through the desktop settings draft', async ({ page }) => {
  await page.goto('/settings?fixture=connected');
  await page.getByRole('link', { name: /网络覆写/ }).click();
  const port = page.getByRole('textbox', { name: '混合端口' });
  const dns = page.getByRole('textbox', { name: '上游 DNS' });
  const bootstrap = page.getByRole('textbox', { name: '引导 DNS' });
  const hosts = page.getByRole('textbox', { name: 'Hosts' });
  const save = page.getByRole('button', { name: '保存草稿' });
  await port.fill('65536');
  await expect(save).toBeDisabled();
  await port.fill('18181');
  await page.getByLabel('IPv6').selectOption('off');
  await dns.fill('https://dns.example.invalid/dns-query');
  await bootstrap.fill('192.0.2.53');
  await hosts.fill('test.example 192.0.2.10');
  await save.click();
  await expect(page.getByRole('status').filter({ hasText: '已保存草稿' })).toBeVisible();
  await expect(page.getByRole('link', { name: '前往配置应用' })).toHaveAttribute('href', '/profiles');
  await page.getByRole('link', { name: '设置', exact: true }).first().click();
  await page.getByRole('link', { name: /网络覆写/ }).click();
  await expect(port).toHaveValue('18181');
  await expect(dns).toHaveValue('https://dns.example.invalid/dns-query');
  await expect(bootstrap).toHaveValue('192.0.2.53');
  await expect(hosts).toHaveValue('test.example 192.0.2.10');
});

test('filters and exports diagnostics through the existing records commands', async ({ page }) => {
  await page.goto('/records?fixture=diagnostics&feed=logs');
  const root = page.locator('html');
  await expect(page.getByRole('link', { name: /内核已就绪/ })).toBeVisible();
  await page.getByRole('searchbox', { name: '搜索记录' }).fill('不存在');
  await page.getByRole('button', { name: '搜索', exact: true }).click();
  await expect(page.getByText('暂无记录', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: '暂停刷新' }).click();
  await expect(page.getByRole('button', { name: '继续刷新' })).toHaveAttribute('aria-pressed', 'true');
  await page.getByRole('button', { name: '导出日志', exact: true }).click();
  const sheet = page.getByRole('dialog', { name: '导出日志' });
  await sheet.getByLabel('起始时间').fill('2026-11-29T00:00');
  await sheet.getByLabel('结束时间').fill('2026-12-01T00:00');
  await sheet.getByRole('button', { name: '导出', exact: true }).click();
  await expect(root).toHaveAttribute('data-record-command', 'exportLogs');
  await expect(root).toHaveAttribute('data-record-range', /^\{"from":"[^"]+Z","until":"[^"]+Z"\}$/);
  await expect(page.getByText('已导出 1 条日志', { exact: true })).toBeVisible();

  await page.getByRole('button', { name: 'DNS', exact: true }).click();
  await expect(page.getByRole('link', { name: /example\.test/ })).toBeVisible();
  await page.getByRole('link', { name: /missing\.fixture\.test.*无地址记录/ }).click();
  await expect(page.getByText('采集时间', { exact: true })).toBeVisible();
  await expect(page.getByText('udp://192.0.2.53:53', { exact: true })).toBeVisible();
  await expect(page.getByText('8 秒', { exact: true })).toBeVisible();
  await page.getByRole('link', { name: '记录', exact: true }).click();
  await page.getByRole('button', { name: '清空 DNS', exact: true }).click();
  await expect(root).toHaveAttribute('data-record-command', 'clearDns');
  await expect(page.getByText('暂无记录', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: '活跃', exact: true }).click();
  await page.getByRole('button', { name: '筛选连接' }).click();
  const filters = page.getByRole('dialog', { name: '筛选连接' });
  await filters.getByLabel('实际出口').fill('东京中转');
  await filters.getByLabel('传输协议').selectOption('udp');
  await filters.getByRole('checkbox', { name: 'Domain(github.com)', exact: true }).check();
  await filters.getByRole('button', { name: '应用筛选' }).click();
  await page.getByRole('link', { name: /github\.com.*东京中转/ }).click();
  await expect(page.getByText('东京中转 ← 开发工具')).toBeVisible();
  await expect(page.getByText('Domain · github.com')).toBeVisible();
  await page.getByRole('button', { name: '关闭连接', exact: true }).click();
  await expect(root).toHaveAttribute('data-record-command', 'close');
  await expect(page.getByRole('button', { name: '关闭连接', exact: true })).toHaveCount(0);
  await expect(page.getByText('东京中转', { exact: true })).toBeVisible();
  await page.getByRole('link', { name: '记录', exact: true }).click();
  await expect(page.getByRole('button', { name: '筛选连接' })).toHaveAttribute('aria-pressed', 'true');
  await expect(page.getByText('暂无记录', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: '筛选连接' }).click();
  await expect(filters.getByRole('checkbox', { name: 'Domain(github.com)', exact: true })).toBeChecked();
  await filters.getByRole('button', { name: '清空筛选', exact: true }).click();
  await expect(page.getByRole('button', { name: '筛选连接' })).toHaveAttribute('aria-pressed', 'false');
});

test('closes the log export sheet without a receipt when Save As is cancelled', async ({ page }) => {
  const now = new Date('2026-11-30T15:30:10Z');
  await page.clock.setFixedTime(now);
  await page.goto('/records?fixture=diagnostics&feed=logs&cancelLogs');
  await page.getByRole('button', { name: '导出日志', exact: true }).click();
  const sheet = page.getByRole('dialog', { name: '导出日志' });
  await sheet.getByRole('button', { name: '导出', exact: true }).click();
  await expect(page.locator('html')).toHaveAttribute('data-record-command', 'exportLogs');
  await expect(page.locator('html')).toHaveAttribute('data-record-range', JSON.stringify({
    from: '2026-11-29T15:31:00.000Z', until: '2026-11-30T15:31:00.000Z',
  }));
  await expect(sheet).toHaveCount(0);
  await expect(page.getByRole('alert')).toHaveCount(0);
  await expect(page.getByText(/^已导出 /)).toHaveCount(0);
});

test.describe('phone in landscape', () => {
  test.use({ viewport: { width: 844, height: 390 }, isMobile: true, hasTouch: true });

  test('keeps the dock and sheet inside the safe area above the keyboard', async ({ page }) => {
    await page.goto('/home?fixture=connected');
    await page.addStyleTag({
      content: ':root { --ios-safe-left: 46px; --ios-safe-right: 8px; --ios-keyboard-inset: 100px !important; }',
    });
    const dock = await page.getByRole('navigation', { name: '主导航' }).boundingBox();
    expect(dock?.y).toBeGreaterThan(180);
    await page.getByRole('button', { name: /流量接管/ }).click();
    const dialog = page.getByRole('dialog', { name: '流量接管' });
    await expect(dialog.getByRole('button', { name: '关闭' })).toBeInViewport();
    await expect.poll(async () => {
      const box = await dialog.boundingBox();
      return !!box && box.x >= 46 && box.x + box.width <= 836 && box.y + box.height <= 291;
    }).toBe(true);
  });
});

test('shows each age identity failure and retries the original import request', async ({ page }) => {
  await page.goto('/profiles/import?fixture=ageImport');
  await page.getByRole('textbox', { name: '订阅链接或配置内容' }).fill('https://one.invalid/\nhttps://two.invalid/\nhttps://three.invalid/');
  await page.getByRole('button', { name: '导入', exact: true }).click();
  await expect(page.getByText('第 1 项：配置已可用')).toBeVisible();
  await expect(page.getByRole('alert')).toHaveCount(2);
  await expect(page.getByRole('alert').nth(0)).toContainText('第 2 项');
  await expect(page.getByRole('alert').nth(0)).toContainText('age 身份文件');
  await expect(page.getByRole('alert').nth(1)).toContainText('第 3 项');
  await expect(page.getByRole('alert').nth(1)).toContainText('age 身份文件');
  const request = await page.locator('html').getAttribute('data-import-request');
  await page.getByRole('button', { name: '重试失败项' }).click();
  await expect(page.getByText('第 3 项：配置已可用')).toBeVisible();
  await expect(page.locator('html')).toHaveAttribute('data-import-request', request!);
  await expect(page.getByRole('alert')).toHaveCount(0);
});

test('masks a pasted age identity and retries the same import after correction', async ({ page }) => {
  await page.goto('/profiles/import?fixture=ageImport&pasteIdentity');
  const source = page.getByRole('textbox', { name: '订阅链接或配置内容' });
  const label = page.getByRole('textbox', { name: '订阅名称（可选）' });
  const identity = page.getByLabel('age 私钥（可选）');
  const submit = page.getByRole('button', { name: '导入', exact: true });
  await expect(identity).toHaveAttribute('type', 'password');
  await source.fill('https://one.invalid/\nhttps://two.invalid/');
  await identity.fill('wrong-key');
  await submit.click();
  await expect(page.getByRole('alert')).toContainText('一次只能导入一份配置');
  await expect(page.locator('html')).not.toHaveAttribute('data-import-request');

  await source.fill('https://one.invalid/');
  await label.fill('我的加密订阅');
  await submit.click();
  await expect(page.getByRole('alert')).toContainText('检查粘贴的 age 私钥');
  const request = await page.locator('html').getAttribute('data-import-request');
  expect(request).toBeTruthy();

  await identity.fill('AGE-SECRET-KEY-FIXTURE');
  await page.getByRole('button', { name: '重试失败项' }).click();
  await expect(page.getByText('第 1 项：配置已可用')).toBeVisible();
  await expect(page.locator('html')).toHaveAttribute('data-import-request', request!);
  await expect(identity).toHaveValue('');
  await expect(label).toHaveValue('');
});

test('creates local proxy and custom YAML profiles from the import page', async ({ page }) => {
  await page.goto('/profiles/import?fixture=connected');
  await page.getByRole('link', { name: '本地代理', exact: true }).click();
  await page.getByLabel('配置名称').fill('本地测试代理');
  await page.getByLabel('代理地址').fill('http://proxy.test:8080/not-an-endpoint');
  await page.getByRole('button', { name: '保存配置' }).click();
  await expect(page.getByRole('alert')).toContainText('请输入有效的 HTTP、HTTPS 或 SOCKS5 代理地址');
  await page.getByLabel('代理地址').fill('socks5://127.0.0.1:1080');
  await page.getByLabel('用户名（可选）').fill('test');
  const password = page.getByLabel('密码（可选）');
  await expect(password).toHaveAttribute('type', 'password');
  await password.fill('test-proxy-password');
  await page.getByRole('button', { name: '保存配置' }).click();
  await expect(page.getByRole('article').filter({ hasText: '本地测试代理' })).toBeVisible();

  await page.getByRole('link', { name: '添加订阅' }).click();
  await page.getByRole('link', { name: '自定义配置', exact: true }).click();
  await page.getByLabel('配置名称').fill('自定义测试配置');
  await page.getByLabel('YAML 配置（可选）').fill('mode: rule\nrules: ["MATCH,DIRECT"]');
  await page.getByRole('button', { name: '保存配置' }).click();
  await expect(page.getByRole('article').filter({ hasText: '自定义测试配置' })).toBeVisible();
});

test('imports a QR image after a cancelled picker and an unreadable image', async ({ page }) => {
  await page.goto('/profiles/import?fixture=qrImport');
  const button = page.getByRole('button', { name: '从二维码图片导入' });
  await button.click();
  await expect(page.locator('html')).toHaveAttribute('data-qr-picker', 'cancelled');
  await expect(page.getByRole('alert')).toHaveCount(0);
  await button.click();
  await expect(page.getByRole('alert')).toContainText('无法读取二维码');
  await button.click();
  await expect(page.getByText('第 1 项：配置已可用')).toBeVisible();
  await page.getByRole('link', { name: '查看配置' }).click();
  await expect(page.getByRole('article').filter({ hasText: 'qr-import.test' })).toBeVisible();
});

test('imports mixed links in order and groups shared nodes as one configuration', async ({ page }) => {
  await page.goto('/profiles/import?fixture=connected');
  await page.getByLabel('订阅链接或配置内容').fill([
    '# copied links', 'https://first.test/subscription https://second.test/subscription',
    'trojan://test@first-node.test:443#First node',
    'https://last.test/subscription', 'socks5://second-node.test:1080#Second node',
    'https://first.test/subscription',
  ].join('\n'));
  await page.getByRole('button', { name: '导入', exact: true }).click();
  await expect(page.getByText(/配置已可用/)).toHaveCount(4);
  await page.getByRole('link', { name: '查看配置' }).click();
  const profiles = page.getByRole('article').filter({ hasText: /first\.test|second\.test|last\.test|测试配置/ });
  await expect(profiles).toHaveText([/first\.test/, /second\.test/, /测试配置/, /last\.test/]);
});

test('exports a local backup and reaches the restore preview without an implicit restore', async ({ page }) => {
  await page.goto('/settings/local-backup?fixture=connected&cancelBackup');
  await page.getByRole('button', { name: '导出本地备份' }).click();
  await expect(page.getByRole('status')).toHaveText('已取消导出');

  await page.goto('/settings?fixture=connected');
  await page.getByRole('link', { name: /^本地备份/ }).click();
  await page.getByRole('button', { name: '导出本地备份' }).click();
  await expect(page.getByRole('status')).toHaveText('备份已保存，包含 2 个配置。');
  await expect(page.getByText(/配置 星河网络 已备份密文.*重新授权 age 身份/)).toBeVisible();
  await page.getByRole('link', { name: '从本地备份恢复' }).click();
  await page.getByRole('button', { name: '选择本地备份' }).click();
  await expect(page.getByText('可恢复 2 个配置')).toBeVisible();
  await expect(page.getByRole('button', { name: '确认恢复' })).toBeVisible();
  await expect(page.getByText('已恢复 2 个配置')).toHaveCount(0);

  await page.goto('/settings/local-backup?fixture=connected&omitBackupProfile');
  await page.getByRole('button', { name: '导出本地备份' }).click();
  await expect(page.getByRole('status')).toHaveText('备份已保存，包含 1 个配置。');
  await expect(page.getByText(/配置 青屿网络.*已跳过/)).toBeVisible();
});

test('previews legacy age subscriptions and confirms restoration explicitly', async ({ page }) => {
  await page.goto('/settings?fixture=connected');
  await page.getByRole('link', { name: '恢复旧版订阅' }).click();
  await expect(page.getByText(/本地配置恢复后默认停用/)).toBeVisible();
  await expect(page.getByRole('button', { name: '确认恢复' })).toHaveCount(0);
  await page.getByRole('button', { name: '选择旧版数据库' }).click();
  await expect(page.getByText('可恢复 2 个配置')).toBeVisible();
  await expect(page.getByText('配置 9007199254740993 需要重新授权 age 身份')).toBeVisible();
  await expect(page.getByText(/在「配置」页点击该订阅的「更新」/)).toBeVisible();
  await expect(page.getByText('已恢复 2 个配置')).toHaveCount(0);
  await page.getByRole('button', { name: '确认恢复' }).click();
  await expect(page.getByText('已恢复 2 个配置')).toBeVisible();
  await expect(page.getByRole('button', { name: '确认恢复' })).toHaveCount(0);
});

test('opts into restoring User-Agent settings and selects a restored preset', async ({ page }) => {
  await page.goto('/settings/legacy-restore?fixture=connected');
  const profiles = page.getByRole('switch', { name: '订阅、缓存和本地配置' });
  const userAgent = page.getByRole('switch', { name: '外观主题与订阅下载设置' });
  await expect(profiles).toBeChecked();
  await expect(userAgent).not.toBeChecked();
  await profiles.click();
  await expect(page.getByRole('button', { name: '选择旧版数据库或备份' })).toBeDisabled();
  await userAgent.click();
  await page.getByRole('button', { name: '选择旧版数据库或备份' }).click();
  await expect(page.getByText('可恢复 2 个配置')).toHaveCount(0);
  await expect(page.getByRole('switch', { name: '同时关闭订阅下载的 TLS 证书校验' })).not.toBeChecked();
  const omission = page.getByText('备份中格式不支持的 User-Agent 预设已跳过。');
  await expect(omission).toBeVisible();
  await page.getByRole('button', { name: '确认恢复' }).click();
  const viewSettings = page.getByRole('link', { name: '查看订阅下载设置' });
  await expect(page.getByText('已保留当前的订阅 TLS 证书校验设置。')).toBeVisible();
  await expect(viewSettings).toBeVisible();
  await expect(omission).toBeVisible();
  await viewSettings.click();
  const presets = page.getByRole('combobox', { name: 'User-Agent 预设' });
  const field = page.getByRole('textbox', { name: '订阅 User-Agent' });
  await expect(field).toHaveValue('FlClashX');
  await presets.selectOption('LegacyPreset/2.0');
  await expect(field).toHaveValue('LegacyPreset/2.0');
  await page.getByRole('button', { name: '保存', exact: true }).click();
  await expect(page.getByRole('button', { name: '保存', exact: true })).toBeDisabled();
  await expect(presets).toHaveValue('LegacyPreset/2.0');
});

test('requests an insecure legacy TLS setting only after reviewing its effect', async ({ page }) => {
  await page.goto('/settings/legacy-restore?fixture=connected');
  const select = page.getByRole('button', { name: '选择旧版数据库或备份' });
  const settings = page.getByRole('switch', { name: '外观主题与订阅下载设置' });
  const consent = page.getByRole('switch', { name: '同时关闭订阅下载的 TLS 证书校验' });
  await select.click();
  await expect(consent).toHaveCount(0);
  await settings.click();
  await select.click();
  await expect(page.getByText(/冒充订阅服务器/)).toBeVisible();
  await expect(consent).not.toBeChecked();
  await consent.click();
  await select.click();
  await expect(consent).not.toBeChecked();
  await consent.click();
  await page.getByRole('button', { name: '确认恢复' }).click();
  await expect(page.getByText('订阅下载的 TLS 证书校验已关闭。')).toBeVisible();
});

test('disables legacy restore when the profile store is unavailable in diagnostic mode', async ({ page }) => {
  await page.goto('/settings/legacy-restore?fixture=diagnosticSafe');
  await expect(page.getByRole('alert')).toHaveText('诊断模式下无法恢复订阅。请以常规模式重新打开应用。');
  await expect(page.getByRole('button', { name: '选择旧版数据库' })).toBeDisabled();
});
