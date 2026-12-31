import { onBeforeUnmount, ref } from 'vue';

/** Reads JSON for one place on the page. Only the newest request counts: an older answer is dropped. */
export function useJson<T>() {
    const loading = ref(false);
    const failed = ref(false);
    let active: AbortController | undefined;

    function cancel() {
        active?.abort();
        active = undefined;
        loading.value = false;
        failed.value = false;
    }

    /** The answer, or null when it failed or a newer request took its place. */
    async function get(url: string): Promise<T | null> {
        cancel();
        const request = new AbortController();
        active = request;
        loading.value = true;
        try {
            const response = await fetch(url, {
                headers: { Accept: 'application/json' },
                signal: request.signal,
            });
            if (!response.ok) throw new Error(`HTTP ${response.status}`);
            const answer = (await response.json()) as T;
            return active === request ? answer : null;
        } catch {
            if (active === request) failed.value = true;
            return null;
        } finally {
            if (active === request) loading.value = false;
        }
    }

    onBeforeUnmount(cancel);

    return { get, cancel, loading, failed };
}
