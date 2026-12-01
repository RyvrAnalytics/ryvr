<script setup lang="ts">
import { Head, Link, router, useForm, usePage } from '@inertiajs/vue3';
import { computed, ref } from 'vue';
import WorkspaceNav from '@/shared/layouts/WorkspaceNav.vue';

type Member = {
    id: number;
    name: string;
    email: string;
    role: string;
    two_factor: boolean;
    is_you: boolean;
    manageable: boolean;
};

const props = defineProps<{
    members: Member[];
    invitations: {
        id: string;
        email: string;
        role: string;
        expires_at: string;
        revocable: boolean;
    }[];
    roles: { value: string; label: string }[];
    canManage: boolean;
}>();

const ROLE_HELP: Record<string, string> = {
    owner: 'Everything, including workspace settings and other owners.',
    admin: 'Manages sites, exclusions, members, keys and embeds.',
    analyst: 'Reads analytics, manages goals and uses the API.',
    viewer: 'Reads and exports analytics.',
};

const page = usePage();
const invitationLink = computed(() => page.props.once?.invitationLink);
const ownerCount = computed(
    () => props.members.filter((m) => m.role === 'owner').length,
);

const invite = useForm({ email: '', role: 'viewer' });
const editing = ref<number | null>(null);
const edit = useForm({ role: 'viewer' });

function startEdit(member: Member) {
    editing.value = member.id;
    edit.role = member.role;
    edit.clearErrors();
}

function saveEdit(member: Member) {
    edit.put(`/workspace/members/${member.id}`, {
        preserveScroll: true,
        onSuccess: () => (editing.value = null),
    });
}

function remove(member: Member) {
    if (window.confirm(`Remove ${member.name}?`))
        router.delete(`/workspace/members/${member.id}`, {
            preserveScroll: true,
        });
}

const onlyOwner = (member: Member) =>
    member.role === 'owner' && ownerCount.value === 1;

const copied = ref(false);
async function copy(text: string) {
    await navigator.clipboard.writeText(text);
    copied.value = true;
}
</script>

<template>
    <Head title="Members" />
    <WorkspaceNav />

    <section class="settings-section">
        <div>
            <h2 class="font-medium">Members</h2>
            <p class="mt-1 text-sm text-muted-foreground">
                Everyone here can see every site. Roles decide what else they
                can do.
            </p>
        </div>
        <ul class="divide-y divide-border rounded-lg border border-border">
            <li
                v-for="member in members"
                :key="member.id"
                class="px-4 py-3 text-sm"
            >
                <div class="flex flex-wrap items-center gap-x-4 gap-y-1">
                    <div class="min-w-0 flex-1">
                        <div>
                            {{ member.name }}
                            <span
                                v-if="member.is_you"
                                class="text-muted-foreground"
                                >(you)</span
                            >
                        </div>
                        <div class="text-xs text-muted-foreground">
                            {{ member.email }}
                        </div>
                    </div>
                    <div class="text-right">
                        <div class="capitalize">{{ member.role }}</div>
                        <div class="text-xs text-muted-foreground">
                            {{
                                member.two_factor
                                    ? 'Two-factor on'
                                    : 'Two-factor off'
                            }}
                        </div>
                    </div>
                    <div class="flex gap-3">
                        <button
                            v-if="member.manageable && editing !== member.id"
                            type="button"
                            class="text-muted-foreground hover:text-foreground"
                            @click="startEdit(member)"
                        >
                            Edit
                        </button>
                        <button
                            v-if="member.manageable"
                            type="button"
                            class="text-destructive hover:underline"
                            @click="remove(member)"
                        >
                            Remove
                        </button>
                        <Link
                            v-if="member.is_you && !onlyOwner(member)"
                            href="/settings/profile"
                            class="text-muted-foreground hover:text-foreground"
                        >
                            Leave
                        </Link>
                    </div>
                </div>
                <form
                    v-if="editing === member.id"
                    class="mt-4 max-w-sm space-y-4 rounded-lg bg-surface p-4"
                    @submit.prevent="saveEdit(member)"
                >
                    <div>
                        <label class="field-label" :for="`role-${member.id}`"
                            >Role</label
                        >
                        <select
                            :id="`role-${member.id}`"
                            v-model="edit.role"
                            class="field-input"
                        >
                            <option
                                v-for="r in roles"
                                :key="r.value"
                                :value="r.value"
                            >
                                {{ r.label }}
                            </option>
                        </select>
                        <p class="field-help">{{ ROLE_HELP[edit.role] }}</p>
                        <p v-if="edit.errors.role" class="field-error">
                            {{ edit.errors.role }}
                        </p>
                    </div>
                    <div class="flex gap-3">
                        <button
                            type="submit"
                            class="btn-primary"
                            :disabled="edit.processing"
                        >
                            Save
                        </button>
                        <button
                            type="button"
                            class="btn-secondary"
                            @click="editing = null"
                        >
                            Cancel
                        </button>
                    </div>
                </form>
            </li>
        </ul>
    </section>

    <section v-if="canManage" class="settings-section">
        <div>
            <h2 class="font-medium">Invite</h2>
            <p class="mt-1 text-sm text-muted-foreground">
                Invitations expire after 7 days.
            </p>
        </div>
        <div class="max-w-xl space-y-5">
            <div
                v-if="invitationLink"
                class="rounded-lg border border-border p-3 text-sm"
            >
                <p class="mb-2">
                    Share this link with the person you invited. It is shown
                    only once.
                </p>
                <div class="flex gap-2">
                    <input
                        :value="invitationLink"
                        readonly
                        class="field-input font-normal"
                        aria-label="Invitation link"
                        @focus="($event.target as HTMLInputElement).select()"
                    />
                    <button
                        type="button"
                        class="btn-secondary shrink-0"
                        @click="copy(invitationLink)"
                    >
                        {{ copied ? 'Copied' : 'Copy' }}
                    </button>
                </div>
            </div>
            <form
                class="space-y-4"
                @submit.prevent="
                    invite.post('/workspace/members/invite', {
                        preserveScroll: true,
                        onSuccess: () => {
                            invite.reset();
                            copied = false;
                        },
                    })
                "
            >
                <div class="grid gap-4 sm:grid-cols-[1fr_10rem]">
                    <div>
                        <label class="field-label" for="invite-email"
                            >Email</label
                        >
                        <input
                            id="invite-email"
                            v-model="invite.email"
                            type="email"
                            class="field-input"
                            required
                        />
                        <p v-if="invite.errors.email" class="field-error">
                            {{ invite.errors.email }}
                        </p>
                    </div>
                    <div>
                        <label class="field-label" for="invite-role"
                            >Role</label
                        >
                        <select
                            id="invite-role"
                            v-model="invite.role"
                            class="field-input"
                        >
                            <option
                                v-for="r in roles"
                                :key="r.value"
                                :value="r.value"
                            >
                                {{ r.label }}
                            </option>
                        </select>
                    </div>
                </div>
                <p class="field-help">{{ ROLE_HELP[invite.role] }}</p>
                <button
                    type="submit"
                    class="btn-primary"
                    :disabled="invite.processing"
                >
                    Invite
                </button>
            </form>
        </div>
    </section>

    <section v-if="invitations.length" class="settings-section">
        <div>
            <h2 class="font-medium">Pending invitations</h2>
        </div>
        <ul class="divide-y divide-border rounded-lg border border-border">
            <li
                v-for="invitation in invitations"
                :key="invitation.id"
                class="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 py-3 text-sm"
            >
                <span class="min-w-0 flex-1 truncate">{{
                    invitation.email
                }}</span>
                <span class="text-muted-foreground capitalize">{{
                    invitation.role
                }}</span>
                <span class="text-xs text-muted-foreground">
                    until
                    {{ new Date(invitation.expires_at).toLocaleDateString() }}
                </span>
                <button
                    v-if="invitation.revocable"
                    type="button"
                    class="text-destructive hover:underline"
                    @click="
                        router.delete(
                            `/workspace/invitations/${invitation.id}`,
                            { preserveScroll: true },
                        )
                    "
                >
                    Revoke
                </button>
            </li>
        </ul>
    </section>
</template>
