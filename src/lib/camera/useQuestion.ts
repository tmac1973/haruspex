/**
 * The camera approval prompt's question, shared by the desktop modal and the
 * remote page (Settings → Remote control), which must not import the store.
 */

import { joinWords } from '#lib/utils/joinWords.ts';

/** What the assistant wants to do with the cameras. */
export type CameraAction = 'look' | 'listen' | 'move' | 'save_preset' | 'read_log';

const VERBS: Record<CameraAction, string> = {
	look: 'look through',
	listen: 'listen on',
	move: 'move',
	save_preset: 'save a preset on',
	read_log: 'read the log of'
};

export interface CameraUse {
	cameras: string[];
	action: CameraAction;
}

/** "Let the assistant look through Kitchen and Porch?" */
export function cameraUseQuestion({ cameras, action }: CameraUse): string {
	return `Let the assistant ${VERBS[action] ?? 'use'} ${joinWords(cameras) || 'a camera'}?`;
}

/** The same to be heard: "look through the Kitchen and Porch cameras". */
export function cameraUseAloud({ cameras, action }: CameraUse): string {
	const which = cameras.length === 0 ? 'a camera' : `the ${joinWords(cameras)} camera`;
	return `${VERBS[action] ?? 'use'} ${which}${cameras.length > 1 ? 's' : ''}`;
}
