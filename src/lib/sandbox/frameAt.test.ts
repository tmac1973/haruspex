import { afterEach, describe, expect, it, vi } from 'vitest';
import type { FrameOptions } from '3d_model_checker_core/three/frame';
import { runFrameAt } from '#lib/sandbox/frameAt.ts';

function options(overrides: Partial<FrameOptions> = {}): FrameOptions {
	return {
		timeoutMs: 10_000,
		onTimeout: (ctl) => ctl.done(),
		onMessage: (_data, ctl) => ctl.done(),
		...overrides
	};
}

function frame(): HTMLIFrameElement {
	const iframe = document.querySelector('iframe');
	if (!iframe) throw new Error('no iframe');
	return iframe;
}

const settle = () => new Promise((r) => setTimeout(r, 0));

afterEach(() => {
	document.querySelectorAll('iframe').forEach((f) => f.remove());
	vi.useRealTimers();
});

describe('runFrameAt', () => {
	it('loads the registered URL in a sandboxed frame and ends on done', async () => {
		const register = vi.fn(async () => 'http://127.0.0.1:4321/host/frame/1');
		const seen: unknown[] = [];
		const run = runFrameAt(
			register,
			'<p>hi</p>',
			options({
				onMessage: (data, ctl) => {
					seen.push(data);
					ctl.done();
				}
			})
		);
		await settle();
		expect(register).toHaveBeenCalledWith('<p>hi</p>');
		const iframe = frame();
		expect(iframe.getAttribute('src')).toBe('http://127.0.0.1:4321/host/frame/1');
		expect(iframe.getAttribute('sandbox')).toBe('allow-scripts');

		// A message from elsewhere is ignored.
		window.dispatchEvent(new MessageEvent('message', { data: { type: 'x' }, source: window }));
		window.dispatchEvent(
			new MessageEvent('message', { data: { type: 'ok' }, source: iframe.contentWindow })
		);
		await run;
		expect(seen).toEqual([{ type: 'ok' }]);
		expect(document.querySelector('iframe')).toBeNull();
	});

	it('does not register when already aborted', async () => {
		const register = vi.fn(async () => 'about:blank');
		const ctrl = new AbortController();
		ctrl.abort();
		await expect(runFrameAt(register, '', options({ signal: ctrl.signal }))).rejects.toThrow();
		expect(register).not.toHaveBeenCalled();
	});

	it('rejects with an AbortError and removes the frame on abort', async () => {
		const ctrl = new AbortController();
		const run = runFrameAt(async () => 'about:blank', '', options({ signal: ctrl.signal }));
		await settle();
		expect(frame()).toBeTruthy();
		ctrl.abort();
		await expect(run).rejects.toMatchObject({ name: 'AbortError' });
		expect(document.querySelector('iframe')).toBeNull();
	});

	it('hands the timeout to the handler', async () => {
		vi.useFakeTimers();
		const onTimeout = vi.fn((ctl: { done(): void }) => ctl.done());
		const run = runFrameAt(async () => 'about:blank', '', options({ timeoutMs: 50, onTimeout }));
		await vi.advanceTimersByTimeAsync(60);
		await run;
		expect(onTimeout).toHaveBeenCalledOnce();
	});

	it('passes a registrar failure through', async () => {
		await expect(
			runFrameAt(async () => Promise.reject(new Error('no room')), '', options())
		).rejects.toThrow('no room');
		expect(document.querySelector('iframe')).toBeNull();
	});
});
