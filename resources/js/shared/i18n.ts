import { usePage } from '@inertiajs/vue3';

// The server shares the active locale and its strings (lang/<locale>.json) with every page. Keys
// are the English text, so a missing translation shows English. No message compiler: the page
// has a strict Content-Security-Policy.

type Replace = Record<string, string | number>;

function strings(): Record<string, string> {
    return (usePage().props?.strings as Record<string, string>) ?? {};
}

export function locale(): string {
    return (usePage().props?.locale as string) || 'en';
}

/** Translates a text and fills in `:name` placeholders. */
export function t(key: string, replace: Replace = {}): string {
    const messages = strings();
    const text = Object.hasOwn(messages, key) ? messages[key] || key : key;
    return text.replace(/:([A-Za-z_]+)/g, (match, name: string) =>
        Object.hasOwn(replace, name) ? String(replace[name]) : match,
    );
}

/** Chooses between the singular and the plural text, as the locale's rules say. */
export function plural(
    count: number,
    one: string,
    other: string,
    replace: Replace = {},
): string {
    const rule = new Intl.PluralRules(locale()).select(count);
    return t(rule === 'one' ? one : other, {
        count: formatInteger(count),
        ...replace,
    });
}

/** Marks a text for translation where it is defined; whoever shows it calls `t`. */
export function translatable(key: string): string {
    return key;
}

const formats = new Map<string, Intl.NumberFormat>();

function numberFormat(
    options: Intl.NumberFormatOptions = {},
): Intl.NumberFormat {
    const key = `${locale()}|${JSON.stringify(options)}`;
    let format = formats.get(key);
    if (!format) {
        format = new Intl.NumberFormat(locale(), options);
        formats.set(key, format);
    }
    return format;
}

export function formatInteger(value: number): string {
    return numberFormat().format(value);
}

export function formatNumberWith(
    value: number,
    options: Intl.NumberFormatOptions,
): string {
    return numberFormat(options).format(value);
}

/** Dates and times in the active locale. */
export function formatDate(
    date: Date | string | number,
    options: Intl.DateTimeFormatOptions,
): string {
    return new Date(date).toLocaleString(locale(), options);
}
