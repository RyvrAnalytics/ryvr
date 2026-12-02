# Translations

RYVR ships in English, French, German and Spanish. Every text a person reads in the dashboard, in a form error or in an email comes from one file per language in `lang/`.

## How a language is chosen

1. The language the person picked on their profile page.
2. Otherwise the first language their browser asks for (`Accept-Language`) that RYVR has. `fr-CA` counts as French.
3. Otherwise the install's default, `APP_LOCALE` (`en` when unset).

A text that a language does not have is shown in English. The page's `<html lang>` follows the choice, and dates and numbers are written the way that language writes them.

## The files

`lang/en.json` maps each English text to itself, and `lang/fr.json` maps the same English text to French:

```json
{
    "Add site": "Ajouter le site",
    "Waiting for the first visit to :domain": "En attente de la première visite sur :domain"
}
```

A word that starts with a colon, such as `:domain`, is a placeholder. The code fills it in, so a translation must keep every placeholder of its English text, spelled the same, and may move it anywhere in the sentence.

The files are built into the server, so a change needs a new build.

## Translating in Rust

`src/platform/lang.rs` holds the helpers:

```rust
use crate::platform::lang::{t, tr};

toast(&t("Site added."))?;
form.fail("domain", tr(":host is not a hostname.", &[("host", host)]));
```

- `t` translates into the language of the request, and `tr` also fills in placeholders.
- `t_in` translates into a given language. Email uses it with the recipient's own choice.
- `translatable("...")` marks a text where it is defined, such as a label in a list, when another place shows it with `t`.

## Translating in Vue

Templates call `t` directly, and scripts import it from `@/shared/i18n`:

```vue
<button>{{ t('Add site') }}</button>
<p>{{ plural(count, ':count visitor', ':count visitors') }}</p>
```

- `plural` picks the singular or the plural text by the rules of the language, and fills in `:count`.
- `formatDate`, `formatInteger` and `formatNumberWith` use `Intl` in the active language.
- When part of a sentence is a link or code, keep the sentence whole and fill the placeholder with `<Trans>`:

```vue
<Trans :text="t('Without JavaScript: add :code to a link.')">
    <template #code><code>data-ryvr-event="Signup"</code></template>
</Trans>
```

The server shares the active language and its texts with every page. The browser keeps the texts until the language changes, so they are not sent again on each visit.

## Adding a text

Write it in English inside `t(...)`, then add it to `lang/en.json` and to every other language. `cargo test --test translations` lists the texts that are missing or no longer used, and any translation whose placeholders differ from its English text.

## Adding a language

1. Copy `lang/en.json` to `lang/<code>.json`, using the two-letter code of the language (`it`, `nl`, `pt`), and translate the values. Keep the keys as they are.
2. Add the file to the list in `src/platform/lang.rs`, and to the list the test in `tests/translations.rs` expects.
3. Run `cargo test --test translations`.

The profile page lists the new language under its own name.

## What stays in English

Answers meant for programs stay in English: the REST API, the MCP server, the errors of the embed endpoints, the commands and the logs. So does the embed library (`public/embed.js`), which runs inside other products and does not load these files. The tracker shows no text.
