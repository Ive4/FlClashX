import { expect, test } from '@playwright/test';
import { join } from 'node:path';

test.use({ viewport: { width: 390, height: 844 } });

test('edits and applies desktop routing from both entry points', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
  await page.goto('/home?fixture=applicationRouting');
  const nav = page.getByRole('navigation', { name: '主导航' });
  const editor = page.getByRole('dialog');

  await expect(page.getByRole('link', { name: '生效配置 日常网络 +1' })).toBeVisible();
  await nav.getByRole('link', { name: '设置' }).click();
  await page.getByRole('link', { name: '应用代理 3 条规则' }).click();
  await expect(page.getByText('连接到本地代理的请求')).toBeVisible();
  await page.getByRole('link', { name: '应用与分流 3 条规则' }).click();
  await page.getByRole('button', { name: '添加应用' }).click();
  await expect(editor.getByRole('button', { name: /^Safari/ })).toHaveCount(0);

  const search = editor.getByRole('searchbox', { name: '进程名称或完整路径' });
  await search.fill('blocked.exe');
  await editor.getByRole('button', { name: '保存', exact: true }).click();
  await expect(editor.getByRole('alert')).toBeVisible();
  await expect(search).toHaveValue('blocked.exe');

  const select = editor.getByRole('button', { name: '选择应用程序' });
  await select.click();
  await expect(page.locator('html')).toHaveAttribute('data-application-picker', 'cancelled');
  await expect(search).toHaveValue('blocked.exe');
  await select.click();
  await expect(search).toHaveValue('Notes.exe');
  await editor.getByLabel('分流方式').selectOption('reject');
  await editor.getByRole('button', { name: '保存', exact: true }).click();
  await expect(page.getByRole('heading', { name: '4 条规则' })).toBeVisible();

  await nav.getByRole('link', { name: '仪表盘' }).click();
  await page.getByRole('link', { name: '应用分流 4 条规则' }).click();
  await expect(page.getByRole('button', { name: 'Notes.exe 拒绝' })).toBeVisible();
  await page.getByRole('button', { name: '企业微信 直连' }).click();
  await editor.getByLabel('分流方式').selectOption('group');
  const groups = editor.getByRole('combobox', { name: '策略组', exact: true });
  await expect(groups.locator('optgroup[label="日常网络"]')).toHaveText('通讯组 · 日常网络');
  const target = groups.locator('optgroup[label="工作网络"] option');
  await expect(target).toHaveText('通讯组 · 工作网络');
  const id = await target.getAttribute('value');
  if (!id) throw new Error('Missing routing target for the work profile');
  await groups.selectOption(id);
  const screenshotDir = process.env.FLCLASH_E2E_SCREENSHOTS;
  if (screenshotDir) await page.screenshot({ path: join(screenshotDir, 'application-routing-390x844.png'), animations: 'disabled' });
  await editor.getByRole('button', { name: '保存', exact: true }).click();

  const company = page.getByRole('button', { name: '企业微信 工作网络 › 通讯组' });
  await company.click();
  await editor.getByLabel('分流方式').selectOption('direct');
  await editor.getByRole('button', { name: '取消', exact: true }).click();
  await expect(company).toBeVisible();

  await page.getByRole('link', { name: /^应用已保存的配置/ }).click();
  const daily = page.getByRole('article').filter({ hasText: '日常网络' });
  await daily.getByRole('button', { name: '应用配置' }).click();
  await expect(daily.getByRole('status')).toHaveText('配置已应用');
  const work = page.getByRole('switch', { name: '启用工作网络' });
  await work.uncheck();
  await page.getByRole('main').getByRole('link', { name: '应用与分流', exact: true }).click();
  await expect(page.getByRole('button', { name: /企业微信.*目标不可用/ })).toBeVisible();

  await page.getByRole('link', { name: /^应用已保存的配置/ }).click();
  await work.check();
  await page.getByRole('main').getByRole('link', { name: '应用与分流', exact: true }).click();
  await expect(company).toBeVisible();

  for (const name of ['Notes.exe', 'Safari', 'Telegram', '企业微信']) {
    await page.getByRole('button', { name: new RegExp('^' + name) }).click();
    await editor.getByRole('button', { name: '移除规则' }).click();
    await editor.getByRole('button', { name: '确认移除' }).click();
    await expect(editor).not.toBeVisible();
  }
  await nav.getByRole('link', { name: '仪表盘' }).click();
  await expect(page.getByRole('link', { name: '应用分流 跟随默认规则' })).toBeVisible();
});
