import { invoke } from '@tauri-apps/api/core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';

import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import ScreenCaptureButton from './ScreenCaptureButton.svelte';

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	vi.mocked(invoke).mockResolvedValue({ dataUrl: 'data:image/jpeg;base64,AA' });
});

afterEach(() => __setTransportRuntimeForTest(null));

describe('ScreenCaptureButton', () => {
	it('hands the whole screen to onCapture from the menu', async () => {
		const onCapture = vi.fn();
		render(ScreenCaptureButton, { onCapture, onFiles: vi.fn() });
		await fireEvent.click(screen.getByRole('button', { name: 'Attach a screenshot' }));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Screen' }));
		await waitFor(() => expect(onCapture).toHaveBeenCalledWith('data:image/jpeg;base64,AA'));
		expect(invoke).toHaveBeenCalledWith('capture_screen', { target: 'screen' });
	});

	it('takes its title and label from the tab using it', () => {
		render(ScreenCaptureButton, {
			onCapture: vi.fn(),
			onFiles: vi.fn(),
			title: 'Send a screenshot to the assistant.',
			label: 'Send a screenshot'
		});
		const button = screen.getByRole('button', { name: 'Send a screenshot' });
		expect(button.getAttribute('title')).toBe('Send a screenshot to the assistant.');
	});

	it('stays shut while its tab is busy', () => {
		render(ScreenCaptureButton, { onCapture: vi.fn(), onFiles: vi.fn(), disabled: true });
		expect(
			(screen.getByRole('button', { name: 'Attach a screenshot' }) as HTMLButtonElement).disabled
		).toBe(true);
	});

	it('holds the button disabled until an async onCapture settles', async () => {
		let settle!: () => void;
		const onCapture = vi.fn(() => new Promise<void>((r) => (settle = r)));
		render(ScreenCaptureButton, { onCapture, onFiles: vi.fn() });
		const button = screen.getByRole('button', { name: 'Attach a screenshot' }) as HTMLButtonElement;
		await fireEvent.click(button);
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Screen' }));
		await waitFor(() => expect(onCapture).toHaveBeenCalled());
		expect(button.disabled).toBe(true);
		settle();
		await waitFor(() => expect(button.disabled).toBe(false));
	});

	it('attaches pictures from this device in a browser, which has no screen to take', async () => {
		__setTransportRuntimeForTest('browser');
		const onFiles = vi.fn();
		const { container } = render(ScreenCaptureButton, { onCapture: vi.fn(), onFiles });
		const input = container.querySelector<HTMLInputElement>('input[type="file"]')!;
		const opened = vi.spyOn(input, 'click');
		await fireEvent.click(screen.getByRole('button', { name: 'Attach pictures' }));
		expect(opened).toHaveBeenCalled();
		expect(screen.queryByRole('menu')).toBeNull();

		const photo = new File(['x'], 'photo.jpg', { type: 'image/jpeg' });
		await fireEvent.change(input, { target: { files: [photo] } });
		expect(onFiles).toHaveBeenCalledWith([photo]);
		expect(invoke).not.toHaveBeenCalled();
	});
});
