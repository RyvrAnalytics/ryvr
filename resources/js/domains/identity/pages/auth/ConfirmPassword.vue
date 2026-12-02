<script setup lang="ts">
import { translatable } from '@/shared/i18n';
import { Form, Head } from '@inertiajs/vue3';
import InputError from '@/shared/components/InputError.vue';
import PasswordInput from '@/domains/identity/components/PasswordInput.vue';
import { Button } from '@/shared/components/ui/button';
import { Label } from '@/shared/components/ui/label';
import { Spinner } from '@/shared/components/ui/spinner';
import { passwordConfirm as passwordConfirmRoutes } from '@/shared/routes';
import { passkeyConfirm as passkeyConfirmRoutes } from '@/shared/routes';
import PasskeyVerify from '@/domains/identity/components/PasskeyVerify.vue';

const store = passwordConfirmRoutes.store;
const confirmOptions = passkeyConfirmRoutes.index;
const confirmStore = passkeyConfirmRoutes.store;

defineOptions({
    layout: {
        title: translatable('Confirm password'),
        description: translatable(
            'This is a secure area of the application. Please confirm your password before continuing.',
        ),
    },
});
</script>

<template>
    <Head :title="t('Confirm password')" />

    <PasskeyVerify
        :routes="{
            options: confirmOptions(),
            submit: confirmStore(),
        }"
        :label="t('Confirm with passkey')"
        :loading-label="t('Confirming…')"
        :separator="t('Or confirm with password')"
    />

    <Form
        v-bind="store.form()"
        reset-on-success
        v-slot="{ errors, processing }"
    >
        <div class="space-y-6">
            <div class="grid gap-2">
                <Label htmlFor="password">{{ t('Password') }}</Label>
                <PasswordInput
                    id="password"
                    name="password"
                    class="mt-1 block w-full"
                    required
                    autocomplete="current-password"
                    autofocus
                />

                <InputError :message="errors.password" />
            </div>

            <div class="flex items-center">
                <Button
                    class="w-full"
                    :disabled="processing"
                    data-test="confirm-password-button"
                >
                    <Spinner v-if="processing" />
                    {{ t('Confirm password') }}
                </Button>
            </div>
        </div>
    </Form>
</template>
