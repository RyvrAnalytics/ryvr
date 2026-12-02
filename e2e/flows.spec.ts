import { expect, test } from '@playwright/test';
import type { Page } from '@playwright/test';

// Runs against an install filled with `ryvr ryvr:demo`.
const EMAIL = 'alex@northwind.test';
const PASSWORD = 'northwind-demo';
const CHROME =
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

function watch(page: Page) {
    const problems: string[] = [];
    page.on('pageerror', (e) => problems.push(String(e)));
    page.on('console', (m) => {
        if (
            m.type() === 'error' &&
            !m.location().url.includes('/icons/') &&
            !/status of 422/.test(m.text())
        )
            problems.push(`${m.text()} ${m.location().url}`);
    });
    return problems;
}

async function signIn(page: Page) {
    await page.goto('/login');
    await page.locator('input[name=email]').fill(EMAIL);
    await page.locator('input[name=password]').fill(PASSWORD);
    await page.locator('button[type=submit]').click();
    await page.waitForURL('**/sites');
}

const stamp = Date.now().toString(36);

test('a new site counts a real visit', async ({ page, browser, baseURL }) => {
    const problems = watch(page);
    await signIn(page);
    await page.goto('/sites/new');
    await page.getByLabel('Domain').fill('not a domain');
    await page.getByLabel('Name').fill('Tracked');
    await page.getByRole('button', { name: 'Add site' }).click();
    await expect(page.getByText('Enter a domain such as')).toBeVisible();
    await page.getByLabel('Domain').fill(`${stamp}.example`);
    await page.getByRole('button', { name: 'Add site' }).click();
    await page.waitForURL(/\/sites\/[0-9a-f-]{36}/);
    const site = new URL(page.url()).pathname;
    await expect(page.getByText('r.js').first()).toBeVisible();
    const key = (await page.content()).match(/ryvr_ingest_[a-z0-9]{24}/)![0];

    // A visitor: an ordinary page on the site's own domain, with the snippet.
    const visitor = await browser.newContext({ userAgent: CHROME });
    await visitor.addInitScript(() =>
        Object.defineProperty(navigator, 'webdriver', { get: () => false }),
    );
    const visit = await visitor.newPage();
    await visit.route(`http://${stamp}.example/**`, (route) =>
        route.fulfill({
            contentType: 'text/html',
            body: `<title>x</title><script defer src="${baseURL}/r.js" data-key="${key}"></script><h1>Hello</h1>`,
        }),
    );
    const sent = visit.waitForResponse((r) => r.url().endsWith('/e'));
    await visit.goto(`http://${stamp}.example/hello?utm_source=e2e`);
    expect((await sent).status()).toBe(202);
    await visit.evaluate(() =>
        (
            window as unknown as {
                ryvr: { track: (n: string, p: object) => void };
            }
        ).ryvr.track('Signup', { plan: 'pro' }),
    );
    await visitor.close();

    // The first-run page notices the visit on its own.
    await expect(page.getByText('/hello').first()).toBeVisible({
        timeout: 30_000,
    });
    await page.goto(`${site}?period=today`);
    await expect(page.getByText('Signup').first()).toBeVisible();
    expect(problems).toEqual([]);
});

test('goals, rules and keys', async ({ page }) => {
    const problems = watch(page);
    await signIn(page);
    await page.goto('/workspace/exclusions');
    await page.getByLabel('Field').selectOption({ label: 'Page path' });
    await page.getByLabel('Condition').selectOption({ label: 'matches regex' });
    await page.getByLabel('Value').fill('(?=x)');
    await page.getByRole('button', { name: 'Add rule' }).click();
    await expect(page.getByText('not a valid regular')).toBeVisible();
    await page.getByLabel('Value').fill(`^/${stamp}$`);
    await page.getByRole('button', { name: 'Add rule' }).click();
    await expect(page.getByText(`^/${stamp}$`)).toBeVisible();
    await page.getByRole('button', { name: 'Pause' }).first().click();
    await expect(
        page.getByRole('button', { name: 'Resume' }).first(),
    ).toBeVisible();

    await page.goto('/workspace/api-keys');
    await page
        .locator('#key-name, input[placeholder="Weekly report script"]')
        .first()
        .fill(`key ${stamp}`);
    await page.getByRole('button', { name: 'Create key' }).click();
    await expect(
        page.getByText(/ryvr_pat_[A-Za-z0-9]{40}/).first(),
    ).toBeVisible();
    await page.reload();
    await expect(page.getByText(/ryvr_pat_[A-Za-z0-9]{40}/)).toHaveCount(0);
    expect(problems).toEqual([]);
});

test('an invited person joins', async ({ page, browser }) => {
    await signIn(page);
    await page.goto('/workspace/members');
    await page.getByLabel('Email').fill(`${stamp}@northwind.test`);
    await page.getByRole('button', { name: 'Invite' }).click();
    const link = await page.getByLabel('Invitation link').inputValue();
    const context = await browser.newContext();
    const guest = await context.newPage();
    await guest.goto(link);
    await guest.getByRole('link', { name: 'Create an account' }).click();
    await guest.locator('input[name=name]').fill('Guest');
    await guest.locator('input[name=email]').fill(`${stamp}@northwind.test`);
    await guest.locator('input[name=password]').fill('a long enough password');
    await guest
        .locator('input[name=password_confirmation]')
        .fill('a long enough password');
    await guest.locator('button[type=submit]').click();
    await guest.waitForURL('**/sites');
    await expect(guest.getByText('Add site')).toHaveCount(0);
    await context.close();
});

test('passkeys', async ({ page, context }) => {
    const problems = watch(page);
    const cdp = await context.newCDPSession(page);
    await cdp.send('WebAuthn.enable');
    await cdp.send('WebAuthn.addVirtualAuthenticator', {
        options: {
            protocol: 'ctap2',
            transport: 'internal',
            hasResidentKey: true,
            hasUserVerification: true,
            isUserVerified: true,
            automaticPresenceSimulation: true,
        },
    });
    await signIn(page);
    await page.goto('/settings/security');
    await page.getByRole('button', { name: 'Add passkey' }).click();
    await page.getByLabel('Passkey name').fill(`key ${stamp}`);
    await page.getByRole('button', { name: 'Register passkey' }).click();
    await expect(page.getByText(`key ${stamp}`)).toBeVisible();

    await context.clearCookies();
    await page.goto('/login');
    await page.getByRole('button', { name: 'Sign in with a passkey' }).click();
    await page.waitForURL('**/sites');

    // The passkey also stands in for the password before sensitive pages.
    await page.goto('/user/confirm-password');
    await page.getByRole('button', { name: 'Confirm with passkey' }).click();
    await page.waitForURL('**/settings/security');
    await expect(page.getByText(`key ${stamp}`)).toBeVisible();
    expect(problems).toEqual([]);
});

test('an embed shows numbers in another page', async ({
    page,
    browser,
    baseURL,
    request,
}) => {
    await signIn(page);
    await page.goto('/workspace/embedding');
    await page.getByLabel('Name').fill(`embed ${stamp}`);
    await page.locator('textarea').first().fill('http://localhost:9');
    await page.getByRole('button', { name: /Create/ }).click();
    await expect(page.getByText('shown only once').first()).toBeVisible();
    const shown = await page
        .locator('textarea[readonly], input[readonly]')
        .evaluateAll((list) =>
            list.map((x) => (x as HTMLInputElement).value).join(' '),
        );
    expect(shown + (await page.content())).toMatch(/ryvr_embed_[\w-]{43}/);
    const kid = (await page.content()).match(/ek_[a-z0-9]{20}/)![0];
    await page.goto('/workspace/api-keys');
    await page
        .locator('input[placeholder="Weekly report script"]')
        .fill('mint');
    await page.getByText('embed:mint').click();
    await page.getByRole('button', { name: 'Create key' }).click();
    const api = (await page
        .getByText(/ryvr_pat_[A-Za-z0-9]{40}/)
        .first()
        .textContent())!.match(/ryvr_pat_[A-Za-z0-9]{40}/)![0];
    const minted = await request.post('/api/v1/embed/tokens', {
        headers: { Authorization: `Bearer ${api}` },
        data: { key_id: kid },
    });
    expect(minted.status()).toBe(200);
    const { token } = await minted.json();

    const context = await browser.newContext();
    const host = await context.newPage();
    const problems = watch(host);
    await host.route('http://localhost:9/**', (route) =>
        route.fulfill({
            contentType: 'text/html',
            body: `<iframe width="900" height="700" src="${baseURL}/embed/v1/${kid}/dashboard#token=${token}"></iframe>`,
        }),
    );
    await host.goto('http://localhost:9/');
    await expect(
        host
            .frameLocator('iframe')
            .getByText(/visitors/i)
            .first(),
    ).toBeVisible({ timeout: 15_000 });
    expect(problems).toEqual([]);
    await context.close();
});

test('pages follow the language of the browser', async ({
    browser,
    baseURL,
}) => {
    const context = await browser.newContext({ baseURL, locale: 'fr-FR' });
    const page = await context.newPage();
    const problems = watch(page);
    await signIn(page);
    await expect(page.locator('html')).toHaveAttribute('lang', 'fr');
    await expect(
        page.getByRole('heading', { name: 'Tous les sites' }),
    ).toBeVisible();
    await page.goto('/settings/profile');
    await expect(page.getByLabel('Langue')).toBeVisible();
    expect(problems).toEqual([]);
    await context.close();
});

test('two-factor can be turned on', async ({ page, request }) => {
    // Last, because it changes how this account signs in.
    await signIn(page);
    await page.goto('/settings/security');
    await page.getByRole('button', { name: 'Enable 2FA' }).click();
    await expect(page.locator('svg[shape-rendering=crispEdges]')).toBeVisible();
    await expect(page.locator('[role=dialog]')).toContainText(
        /[A-Z2-7]{32}|setup/i,
    );
    void request;
});
