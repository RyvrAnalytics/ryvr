<script setup lang="ts">
import { Link, usePage } from '@inertiajs/vue3';
import { computed } from 'vue';
import { t } from '@/shared/i18n';

const page = usePage();
const can = computed(() => page.props.workspace?.can ?? {});

const items = computed(() =>
    [
        { label: t('General'), href: '/workspace', show: true },
        { label: t('Members'), href: '/workspace/members', show: true },
        {
            label: t('Exclusions'),
            href: '/workspace/exclusions',
            show: true,
        },
        {
            label: t('API and MCP'),
            href: '/workspace/api-keys',
            show: can.value['api.use'],
        },
        {
            label: t('Embedding'),
            href: '/workspace/embedding',
            show: can.value['embeds.manage'],
        },
    ].filter((i) => i.show),
);

const isActive = (href: string) =>
    href === '/workspace'
        ? page.url === '/workspace'
        : page.url.startsWith(href);
</script>

<template>
    <div class="mb-8">
        <h1 class="text-3xl font-light tracking-tight">
            {{ page.props.workspace?.name }}
        </h1>
        <nav
            class="mt-4 flex flex-wrap gap-x-5 gap-y-1 border-b border-border"
            :aria-label="t('Workspace')"
        >
            <Link
                v-for="item in items"
                :key="item.href"
                :href="item.href"
                class="-mb-px border-b-2 pb-2 text-sm"
                :class="
                    isActive(item.href)
                        ? 'border-foreground'
                        : 'border-transparent text-muted-foreground hover:text-foreground'
                "
                :aria-current="isActive(item.href) ? 'page' : undefined"
            >
                {{ item.label }}
            </Link>
        </nav>
    </div>
</template>
