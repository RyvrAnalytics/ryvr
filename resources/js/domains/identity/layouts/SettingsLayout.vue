<script setup lang="ts">
import { Link } from '@inertiajs/vue3';
import { useCurrentUrl } from '@/shared/composables/useCurrentUrl';
import { toUrl } from '@/shared/utils';
import { appearance as appearanceRoutes } from '@/shared/routes';
import { profile as profileRoutes } from '@/shared/routes';
import { security as securityRoutes } from '@/shared/routes';
import type { NavItem } from '@/shared/types';
import { translatable } from '@/shared/i18n';

const editAppearance = appearanceRoutes.edit;
const editProfile = profileRoutes.edit;
const editSecurity = securityRoutes.edit;

const items: NavItem[] = [
    { title: translatable('Profile'), href: editProfile() },
    { title: translatable('Security'), href: editSecurity() },
    { title: translatable('Appearance'), href: editAppearance() },
];

const { isCurrentOrParentUrl } = useCurrentUrl();
</script>

<template>
    <div>
        <div class="mb-8">
            <h1 class="text-3xl font-light tracking-tight">
                {{ t('Your account') }}
            </h1>
            <nav
                class="mt-4 flex flex-wrap gap-x-5 gap-y-1 border-b border-border"
                :aria-label="t('Account')"
            >
                <Link
                    v-for="item in items"
                    :key="toUrl(item.href)"
                    :href="item.href"
                    class="-mb-px border-b-2 pb-2 text-sm"
                    :class="
                        isCurrentOrParentUrl(item.href)
                            ? 'border-foreground'
                            : 'border-transparent text-muted-foreground hover:text-foreground'
                    "
                    :aria-current="
                        isCurrentOrParentUrl(item.href) ? 'page' : undefined
                    "
                >
                    {{ t(item.title) }}
                </Link>
            </nav>
        </div>

        <section class="panel max-w-2xl space-y-12 p-6">
            <slot />
        </section>
    </div>
</template>
