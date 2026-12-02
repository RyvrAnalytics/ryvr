<script setup lang="ts">
import { translatable } from '@/shared/i18n';
import { Form, Head } from '@inertiajs/vue3';
import InputError from '@/shared/components/InputError.vue';
import TextLink from '@/shared/components/TextLink.vue';
import { Button } from '@/shared/components/ui/button';
import { Input } from '@/shared/components/ui/input';
import { Label } from '@/shared/components/ui/label';
import { Spinner } from '@/shared/components/ui/spinner';
import { login } from '@/shared/routes';
import { password as passwordRoutes } from '@/shared/routes';

const email = passwordRoutes.email;

defineOptions({
    layout: {
        title: translatable('Forgot password'),
        description: translatable(
            'Enter your email to receive a password reset link',
        ),
    },
});

defineProps<{
    status?: string;
}>();
</script>

<template>
    <Head :title="t('Forgot password')" />

    <div
        v-if="status"
        class="mb-4 text-center text-sm font-medium text-green-600"
    >
        {{ status }}
    </div>

    <div class="space-y-6">
        <Form v-bind="email.form()" v-slot="{ errors, processing }">
            <div class="grid gap-2">
                <Label for="email">{{ t('Email address') }}</Label>
                <Input
                    id="email"
                    type="email"
                    name="email"
                    autocomplete="off"
                    v-focus
                    placeholder="email@example.com"
                />
                <InputError :message="errors.email" />
            </div>

            <div class="my-6 flex items-center justify-start">
                <Button
                    class="w-full"
                    :disabled="processing"
                    data-test="email-password-reset-link-button"
                >
                    <Spinner v-if="processing" />
                    {{ t('Email password reset link') }}
                </Button>
            </div>
        </Form>

        <div class="space-x-1 text-center text-sm text-muted-foreground">
            <span>{{ t('Or, return to') }}</span>
            <TextLink :href="login()">{{ t('log in') }}</TextLink>
        </div>
    </div>
</template>
