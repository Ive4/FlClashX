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
