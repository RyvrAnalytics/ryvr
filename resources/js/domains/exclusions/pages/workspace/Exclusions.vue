<script setup lang="ts">
import { Head } from '@inertiajs/vue3';
import BuiltInFilters from '@/domains/exclusions/components/BuiltInFilters.vue';
import ExclusionRules from '@/domains/exclusions/components/ExclusionRules.vue';
import type { Rule } from '@/domains/exclusions/components/ExclusionRules.vue';
import WorkspaceNav from '@/shared/layouts/WorkspaceNav.vue';

defineProps<{
    rules: Rule[];
    fields: {
        value: string;
        label: string;
        operators: { value: string; label: string }[];
    }[];
    canManage: boolean;
    clientIp: string;
}>();
</script>

<template>
    <Head :title="t('Exclusions')" />
    <WorkspaceNav />

    <section class="settings-section">
        <div>
            <h2 class="font-medium">{{ t('Rules for every site') }}</h2>
            <p class="mt-1 text-sm text-muted-foreground">
                {{
                    t(
                        'Exclude your office, your own monitoring, internal tools or test traffic everywhere at once. Sites can add their own rules in their settings.',
                    )
                }}
            </p>
        </div>
        <div class="max-w-2xl">
            <ExclusionRules
                :rules="rules"
                :fields="fields"
                base-url="/workspace/exclusions"
                :can-manage="canManage"
                :client-ip="clientIp"
            />
        </div>
    </section>

    <section class="settings-section">
        <div>
            <h2 class="font-medium">{{ t('Always filtered') }}</h2>
        </div>
        <div class="max-w-2xl">
            <BuiltInFilters />
        </div>
    </section>
</template>
