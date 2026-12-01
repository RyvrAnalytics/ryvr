<script setup lang="ts">
import type { HTMLAttributes } from 'vue';
import type { AlertVariants } from '@/shared/components/ui/alert';
import { cn } from '@/shared/utils';
import { alertVariants } from '@/shared/components/ui/alert';

const props = defineProps<{
    class?: HTMLAttributes['class'];
    variant?: AlertVariants['variant'];
}>();
</script>

<template>
    <div
        data-slot="alert"
        :class="cn(alertVariants({ variant }), props.class)"
        role="alert"
    >
        <slot />
    </div>
</template>
