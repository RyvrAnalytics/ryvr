// The app's addresses, in the shapes links (url, method) and forms (action, method) expect.
type Method = 'get' | 'post' | 'put' | 'patch' | 'delete';

function route<M extends Method>(method: M, url: string) {
    const make = () => ({ url, method });
    return Object.assign(make, {
        url: () => url,
        form: () => ({ action: url, method }),
    });
}

export const home = route('get', '/');
export const login = route('get', '/login');
export const register = route('get', '/register');
export const logout = route('post', '/logout');

export const loginForm = { store: route('post', '/login') };
export const registerForm = { store: route('post', '/register') };
export const twoFactorLogin = { store: route('post', '/two-factor-challenge') };
export const password = {
    request: route('get', '/forgot-password'),
    email: route('post', '/forgot-password'),
    update: route('post', '/reset-password'),
};
export const passwordConfirm = {
    store: route('post', '/user/confirm-password'),
};

export const profile = {
    edit: route('get', '/settings/profile'),
    update: route('patch', '/settings/profile'),
    destroy: route('delete', '/settings/profile'),
};
export const security = {
    edit: route('get', '/settings/security'),
    update: route('put', '/settings/password'),
};
export const appearance = { edit: route('get', '/settings/appearance') };
export const twoFactor = {
    enable: route('post', '/user/two-factor-authentication'),
    disable: route('delete', '/user/two-factor-authentication'),
    confirm: route('post', '/user/confirmed-two-factor-authentication'),
    qrCode: route('get', '/user/two-factor-qr-code'),
    secretKey: route('get', '/user/two-factor-secret-key'),
    recoveryCodes: route('get', '/user/two-factor-recovery-codes'),
    regenerateRecoveryCodes: route('post', '/user/two-factor-recovery-codes'),
};
export const passkeys = {
    destroy: {
        url: (id: number | string) => `/user/passkeys/${id}`,
    },
};
export const passkeyConfirm = {
    index: route('get', '/passkeys/confirm/options'),
    store: route('post', '/passkeys/confirm'),
};
