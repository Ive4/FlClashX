import { expect, test } from '@playwright/test';

for (const provider of ['GitHub', 'Gitee']) {
  test(`${provider} backup verifies the token and confirms replacement and restore`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.addInitScript(() => localStorage.setItem('flclashx.disclaimer', '1'));
    await page.goto('/settings?fixture=connected');
    await page.getByRole('link', { name: new RegExp(`^${provider}`) }).click();

    const token = page.getByLabel('个人访问令牌');
    await expect(token).toBeEnabled();
    await expect(page.getByRole('button', { name: '在浏览器授权' })).toHaveCount(0);
    const connect = page.getByRole('button', { name: `连接 ${provider}` });
    await token.fill('rejected-test-token');
    await connect.click();
    await expect(page.getByRole('alert')).toContainText('检查令牌');
    await token.fill('test-provider-token');
    await connect.click();
    await expect(page.getByText('已连接 fixture-account')).toBeVisible();
    await expect(token).toHaveValue('');
    await expect(page.getByText('暂无备份')).toBeVisible();

    const password = page.getByLabel('备份密码', { exact: true });
    await password.fill('fixture backup password');
    await page.getByRole('button', { name: '创建私有备份' }).click();
    await expect(page.getByText('备份已上传，包含 2 个配置。')).toBeVisible();
    await expect(password).toHaveValue('');
    await expect(page.getByLabel('远端备份')).toHaveValue('archive1');
    await password.fill('fixture backup password');
    const replace = page.getByRole('button', { name: '替换选中备份' });
    await replace.click();
    const confirmation = page.getByRole('dialog', { name: '替换远端备份' });
    await confirmation.getByRole('button', { name: '取消' }).click();
    await expect(page.locator('html')).toHaveAttribute('data-snippet-writes', '1');
    await replace.click();
    await confirmation.getByRole('button', { name: '确认替换' }).click();
    await expect(page.locator('html')).toHaveAttribute('data-snippet-writes', '2');

    const merge = page.getByRole('button', { name: '合并到选中备份' });
    const mergeConfirmation = page.getByRole('dialog', { name: '合并到远端备份' });
    await password.fill('rejected backup password');
    await merge.click();
    await mergeConfirmation.getByRole('button', { name: '确认合并' }).click();
    await expect(page.getByRole('alert')).toContainText('无法解密备份');
    await expect(page.locator('html')).toHaveAttribute('data-snippet-writes', '2');
    await password.fill('fixture backup password');
    await merge.click();
    await mergeConfirmation.getByRole('button', { name: '确认合并' }).click();
    await expect(page.locator('html')).toHaveAttribute('data-snippet-merged', 'archive1');

    await page.getByRole('link', { name: '恢复选中备份' }).click();
    await expect(page.getByRole('heading', { name: `从 ${provider} 恢复` })).toBeVisible();
    await password.fill('rejected test password');
    const preview = page.getByRole('button', { name: '解密并预览' });
    await preview.click();
    await expect(page.getByRole('alert')).toContainText('无法解密备份');
    await expect(page.getByRole('button', { name: '确认恢复' })).toHaveCount(0);
    await password.fill('fixture backup password');
    await preview.click();
    await expect(page.getByText('可恢复 2 个配置')).toBeVisible();
    await expect(page.getByText('已恢复 2 个配置')).toHaveCount(0);
    await page.getByRole('button', { name: '确认恢复' }).click();
    await expect(page.getByText('已恢复 2 个配置')).toBeVisible();
  });
}
