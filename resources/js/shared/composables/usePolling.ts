import { onBeforeUnmount, onMounted } from 'vue';

/**
 * Reads JSON every so often while the page is visible, one request at a time. A failed read is tried
 * again at the next turn.
 */
export function usePolling<T>(
    url: () => string,
    interval: number,
    receive: (answer: T) => void,
) {
    let timer: ReturnType<typeof setInterval> | undefined;
    let active: AbortController | undefined;

    async function read() {
        if (document.hidden || active) return;
        const request = new AbortController();
        active = request;
        try {
            const response = await fetch(url(), {
                headers: { Accept: 'application/json' },
                signal: request.signal,
            });
            const answer = response.ok ? ((await response.json()) as T) : null;
            if (answer && !request.signal.aborted) receive(answer);
        } catch {
            // The next turn tries again.
        } finally {
            active = undefined;
        }
    }

    function stop() {
        clearInterval(timer);
        active?.abort();
    }

    onMounted(() => {
        timer = setInterval(() => void read(), interval);
    });
    onBeforeUnmount(stop);

    return { stop };
}
