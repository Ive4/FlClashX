import { expect, test } from '@playwright/test';

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
});

test('filters the library by source and restores the full list when deselected', async ({ page }) => {
  await page.goto('/profiles?fixture=subscriptionSchedule&from=home');
  const files = page.getByRole('article').getByRole('heading');
  await expect(files).toHaveCount(2);
  const folders = page.getByRole('group', { name: '配置来源分类' });
  const remote = folders.getByRole('button', { name: /订阅/ });
  const local = folders.getByRole('button', { name: /本地配置/ });
  await remote.click();
  await expect(files).toHaveCount(1);
  const remoteName = await files.innerText();
  await local.click();
  await expect(files).toHaveCount(1);
  await expect(files).not.toHaveText(remoteName);
  await local.click();
  await expect(files).toHaveCount(2);
  await expect(page).toHaveURL(/from=home/);
});

test('saves subscription order and keeps it when opening the subscription picker', async ({ page }) => {
  await page.goto('/profiles?fixture=connected');
  const names = page.getByRole('article').getByRole('heading');
  await expect(names).toHaveText(['青屿网络', '星河网络']);
  const sort = page.getByRole('button', { name: '订阅排序' });
  const dialog = page.getByRole('dialog', { name: '订阅排序' });
  await sort.click();
  await expect(dialog.getByRole('button', { name: '保存', exact: true })).toBeDisabled();
  await dialog.getByRole('button', { name: '上移 星河网络' }).click();
  await dialog.getByRole('button', { name: '取消' }).click();
  await expect(names).toHaveText(['青屿网络', '星河网络']);

  await sort.click();
  await dialog.getByRole('button', { name: '下移 青屿网络' }).click();
  await dialog.getByRole('button', { name: '保存', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator('html')).toHaveAttribute('data-profile-command', 'reorder');
  await expect(names).toHaveText(['星河网络', '青屿网络']);
  await page.getByRole('button', { name: '切换订阅' }).click();
  const picker = page.getByRole('dialog', { name: '切换订阅' });
  await expect(picker.getByRole('switch')).toHaveCount(2);
  await expect(picker.getByRole('switch').first()).toHaveAccessibleName('启用星河网络');
  await expect(picker.getByRole('switch', { name: '启用青屿网络' })).toBeChecked();
});

test('requires confirmation before removing the subscription in use', async ({ page }) => {
  await page.goto('/profiles?fixture=connected');
  const menuButton = page.getByRole('button', { name: '更多操作，青屿网络' });
  const confirmation = page.getByRole('dialog', { name: '删除订阅' });
  await menuButton.click();
  await page.getByRole('button', { name: '删除订阅' }).click();
  await expect(confirmation).toContainText('删除「青屿网络」');
  await expect(confirmation).toContainText('当前连接会继续使用已加载的配置');
  await confirmation.getByRole('button', { name: '取消' }).click();
  await expect(menuButton).toBeVisible();
  await expect(page.locator('html')).not.toHaveAttribute('data-profile-command', 'delete');

  await menuButton.click();
  await page.getByRole('button', { name: '删除订阅' }).click();
  await confirmation.getByRole('button', { name: '确认删除' }).click();
  await expect(confirmation).toHaveCount(0);
  await expect(page.locator('html')).toHaveAttribute('data-profile-command', 'delete');
  await expect(page.getByRole('article').getByRole('heading')).toHaveText(['星河网络']);
  await expect(page.getByRole('button', { name: '订阅排序' })).toBeDisabled();
});

test('requests a native link copy only for remote subscriptions and reports the result', async ({ page }) => {
  await page.goto('/profiles?fixture=profileTransfer');
  await page.getByRole('button', { name: '更多操作，星河网络' }).click();
  await expect(page.getByRole('button', { name: '复制订阅链接' })).toHaveCount(0);
  await page.getByRole('button', { name: '关闭' }).last().click();
  const remote = page.getByRole('article').filter({ hasText: '青屿网络' });
  await remote.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('button', { name: '复制订阅链接' }).click();
  await expect(remote.getByRole('status')).toHaveText('订阅链接已复制');
  await expect(page.locator('html')).toHaveAttribute('data-copied-profile', /^\d+$/);
});

test('keeps export available after closing the native picker and reports a saved file', async ({ page }) => {
  await page.goto('/profiles?fixture=profileTransfer');
  const profile = page.getByRole('article').filter({ hasText: '星河网络' });
  await profile.getByRole('button', { name: '更多操作，星河网络' }).click();
  await page.getByRole('button', { name: '导出配置' }).click();
  const sheet = page.getByRole('dialog', { name: '导出配置' });
  const save = sheet.getByRole('button', { name: '选择保存位置' });
  await save.click();
  await expect(page.locator('html')).toHaveAttribute('data-exported-profile', 'cancelled');
  await expect(save).toBeEnabled();
  await save.click();
  await expect(sheet).toHaveCount(0);
  await expect(profile.getByRole('status')).toHaveText('配置已导出');
});

test('shows the host-provided subscription QR image only for remote profiles', async ({ page }) => {
  await page.goto('/profiles?fixture=profileTransfer');
  await page.getByRole('button', { name: '更多操作，星河网络' }).click();
  await expect(page.getByRole('button', { name: '查看二维码' })).toHaveCount(0);
  await page.getByRole('dialog').getByRole('button', { name: '关闭' }).click();
  await page.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('button', { name: '查看二维码' }).click();
  const dialog = page.getByRole('dialog', { name: '订阅二维码' });
  const image = dialog.getByRole('img', { name: '订阅链接二维码' });
  await expect(image).toBeVisible();
  await expect.poll(() => image.evaluate((element) => element instanceof HTMLImageElement && element.naturalWidth)).toBeGreaterThan(0);
  await expect(dialog).toContainText('青屿网络');
  await dialog.getByRole('button', { name: '关闭' }).click();
  await expect(image).toHaveCount(0);
});

test('offers link copying when a subscription URL is too long for a QR code', async ({ page }) => {
  await page.goto('/profiles?fixture=profileTransfer&longQrLink');
  await page.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('button', { name: '查看二维码' }).click();
  const dialog = page.getByRole('dialog', { name: '订阅二维码' });
  await expect(dialog.getByRole('alert')).toContainText('可以复制订阅链接分享');
  await expect(dialog.getByRole('img')).toHaveCount(0);
});

test('retries a subscription credential in place without displaying the saved URL', async ({ page }) => {
  await page.goto('/profiles?fixture=profileTransfer');
  const profile = page.getByRole('article').filter({ hasText: '青屿网络' });
  await profile.getByRole('button', { name: '更多操作，青屿网络' }).click();
  await page.getByRole('button', { name: '更新订阅链接或私钥' }).click();
  const sheet = page.getByRole('dialog', { name: '更新订阅链接或私钥' });
  const save = sheet.getByRole('button', { name: '验证并保存' });
  await expect(sheet.getByRole('textbox', { name: '新订阅链接' })).toHaveValue('');
  await expect(save).toBeDisabled();
  await sheet.getByRole('combobox', { name: 'age 私钥' }).selectOption('paste');
  const key = sheet.getByLabel('新 age 私钥');
  await expect(key).toHaveAttribute('type', 'password');
  await key.fill('AGE-SECRET-KEY-WRONG');
  await save.click();
  await expect(sheet.getByRole('alert')).toHaveText('请检查新私钥是否有效且与此订阅匹配。');
  await expect(page.locator('html')).not.toHaveAttribute('data-repaired-subscription', /^\d+$/);
  await key.fill('AGE-SECRET-KEY-ACCEPTED');
  await save.click();
  await expect(sheet).toHaveCount(0);
  await expect(profile.getByRole('status')).toHaveText('订阅已更新');
});

test('completes a YAML word and navigates a block in the current UTF-16 draft', async ({ page }) => {
  await page.goto('/profiles?fixture=connected');
  await page.getByRole('article').filter({ hasText: '青屿网络' }).getByRole('button', { name: /^编辑/ }).click();
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  const content = dialog.getByRole('textbox', { name: '配置内容' });
  const draft = '# 😃\nmode: rule\nroutes:\n  group:\n    primary: direct\nalias: rouXYZ';
  await content.fill(draft.replace(/\n/g, '\r\n'));
  await content.evaluate((element) => {
    if (!(element instanceof HTMLTextAreaElement)) throw new Error('Expected an editor');
    const cursor = element.value.lastIndexOf('rouXYZ') + 3;
    element.setSelectionRange(cursor, cursor);
  });
  await dialog.getByRole('button', { name: '词语补全' }).click({ timeout: 2500 });
  await dialog.getByRole('button', { name: 'routes', exact: true }).click();
  const completed = draft.replace('rouXYZ', 'routes');
  await expect(content).toHaveValue(completed);
  await expect(content).toBeFocused();

  await dialog.getByRole('button', { name: '结构导航' }).click();
  await expect(dialog.getByRole('button', { name: '第 4–5 行 · 缩进 1 层' })).toBeVisible();
  await dialog.getByRole('button', { name: '第 3–5 行', exact: true }).click();
  await expect(content).toBeFocused();
  await expect.poll(() => content.evaluate((element) =>
    element instanceof HTMLTextAreaElement && [element.selectionStart, element.selectionEnd],
  )).toEqual([completed.indexOf('routes:'), completed.indexOf('routes:')]);
  await expect(content).toHaveValue(completed);
  await dialog.getByRole('button', { name: '保存', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator('html')).toHaveAttribute('data-profile-command', 'saveDraft');
});

test('keeps the existing draft revision when the YAML text is reverted before saving', async ({ page }) => {
  await page.goto('/profiles?fixture=connected');
  await page.getByRole('article').filter({ hasText: '青屿网络' }).getByRole('button', { name: /^编辑/ }).click();
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  const content = dialog.getByRole('textbox', { name: '配置内容' });
  const original = await content.inputValue();
  await content.fill(`${original}\n# transient note`);
  await dialog.getByRole('button', { name: '跳转到匹配括号' }).click();
  await expect(dialog.getByRole('status')).toHaveText('未找到匹配括号');
  await content.fill(original);
  await dialog.getByRole('button', { name: '保存', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator('html')).not.toHaveAttribute('data-profile-command', 'saveDraft');
});

test('collapses and expands a YAML block without changing what is saved', async ({ page }) => {
  await page.goto('/profiles?fixture=connected');
  const profile = page.getByRole('article').filter({ hasText: '青屿网络' });
  await profile.getByRole('button', { name: /^编辑/ }).click();
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  const content = dialog.getByRole('textbox', { name: '配置内容' });
  const draft = `# ${'😃'.repeat(90)} outside preview\nmode: rule\nroutes:\n  group:\n    primary: direct  \nalias: routes\n`;
  await content.fill(draft);
  await content.press('Control+Home');
  const navigation = dialog.getByRole('button', { name: '结构导航' });
  const fold = dialog.getByRole('button', { name: '折叠第 3–5 行' });
  await navigation.click();
  await fold.click({ timeout: 2500 });

  const preview = dialog.getByRole('region', { name: '配置内容（折叠预览）' });
  const expand = preview.getByRole('button', { name: '展开第 3–5 行' });
  await expect(preview).toContainText('routes:');
  await expect(preview).toContainText('alias: routes');
  await expect(preview).not.toContainText('primary: direct');
  await expect(preview).not.toContainText('outside preview');
  await expect(content).not.toBeVisible();
  await expect(expand).toBeFocused();
  await expand.click();
  await expect(content).toBeFocused();
  await expect(content).toHaveValue(draft);
  await expect.poll(() => content.evaluate((element) =>
    element instanceof HTMLTextAreaElement && [element.selectionStart, element.selectionEnd],
  )).toEqual([0, 0]);

  await navigation.click();
  await fold.click();
  await dialog.getByRole('button', { name: '保存', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator('html')).toHaveAttribute('data-profile-command', 'saveDraft');
  await profile.getByRole('button', { name: /^编辑/ }).click();
  await expect(content).toHaveValue(draft);
});

test('ignores a completion from a superseded draft and keeps overlong prefixes out of IPC', async ({ page }) => {
  await page.goto('/profiles?fixture=editorPending');
  await page.getByRole('article').filter({ hasText: '青屿网络' }).getByRole('button', { name: /^编辑/ }).click();
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  const content = dialog.getByRole('textbox', { name: '配置内容' });
  const complete = dialog.getByRole('button', { name: '词语补全' });
  const root = page.locator('html');
  await content.fill(`key: ${'国'.repeat(86)}`);
  await content.press('End');
  await complete.click({ timeout: 2500 });
  await expect(dialog.getByRole('status')).toHaveText('光标前没有可补全的词');
  await expect(root).not.toHaveAttribute('data-pending-editor', /.+/);

  await content.fill('routes: []\nrouteAlias: rou');
  await content.press('End');
  await complete.click();
  await expect(root).toHaveAttribute('data-pending-editor', /.+/);
  const old = await root.getAttribute('data-pending-editor');
  if (!old) throw new Error('Expected an in-flight completion');
  await content.fill('mode: changed');
  await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:editor')));
  await expect(root).toHaveAttribute('data-returned-editor', old);
  await expect(dialog.getByRole('button', { name: 'routes', exact: true })).toHaveCount(0);
  await expect(content).toHaveValue('mode: changed');
});

test('does not save from a closed editor after an in-flight comparison ends', async ({ page }) => {
  await page.goto('/profiles?fixture=editorPending');
  await page.getByRole('article').filter({ hasText: '青屿网络' }).getByRole('button', { name: /^编辑/ }).click();
  const dialog = page.getByRole('dialog', { name: '编辑订阅' });
  await expect(dialog.getByRole('button', { name: '跳转到匹配括号' })).toBeEnabled();
  await dialog.getByRole('textbox', { name: '配置内容' }).fill('mode: changed');
  await dialog.getByRole('button', { name: '保存', exact: true }).click();
  const root = page.locator('html');
  await expect(root).toHaveAttribute('data-pending-editor', /.+/);
  const old = await root.getAttribute('data-pending-editor');
  if (!old) throw new Error('Expected an in-flight comparison');
  await dialog.getByRole('button', { name: '关闭' }).click();
  await expect(dialog).toHaveCount(0);
  await page.evaluate(() => window.dispatchEvent(new Event('flclash:e2e:editor')));
  await expect(root).toHaveAttribute('data-returned-editor', old);
  await expect(root).toHaveAttribute('data-released-editor', old);
  await expect(root).not.toHaveAttribute('data-profile-command', 'saveDraft');
});
