<script setup lang="ts">
import { computed } from 'vue';

// Shows a translated text whose :placeholders are filled by slots of the same name, so a
// sentence stays whole for translators while parts of it are links or code.
const props = defineProps<{ text: string }>();

const parts = computed(() =>
    props.text
        .split(/(:[A-Za-z_]+)/)
        .filter((part) => part !== '')
        .map((part) =>
            part.startsWith(':')
                ? { slot: part.slice(1), text: part }
                : { slot: null, text: part },
        ),
);
</script>

<template>
    <template v-for="(part, i) in parts" :key="i">
        <slot v-if="part.slot && $slots[part.slot]" :name="part.slot" />
        <template v-else>{{ part.text }}</template>
    </template>
</template>
