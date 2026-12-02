<script setup lang="ts">
import { Head } from '@inertiajs/vue3';
import AppearanceTabs from '@/domains/identity/components/AppearanceTabs.vue';
import Heading from '@/shared/components/Heading.vue';
</script>

<template>
    <Head :title="t('Appearance settings')" />

    <h1 class="sr-only">{{ t('Appearance settings') }}</h1>

    <div class="space-y-6">
        <Heading
            variant="small"
            :title="t('Appearance settings')"
            :description="t('Update the appearance settings for your account')"
        />
        <AppearanceTabs />
    </div>
</template>
