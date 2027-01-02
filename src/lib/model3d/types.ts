/**
 * The 3D generation layer's shapes. Settings → 3D generation keeps two lists:
 * the models that turn a picture into a 3D model (`model3dModels`), and the
 * ones that rig it (`rigModels`). `generate_3d_model` and `rig_3d_model` run
 * in Rust (`haruspex-services` `host_tools::media::model_3d`), which reads the
 * same lists.
 */

import type { GenerationEntry } from '#lib/generation/entry.ts';

/** Which list a model is in, as llama-toolchest's `meta.kind` names it. */
export type Model3dKind = '3d' | 'rig';

/** Which kind of server a model is on: only llama-toolchest so far. */
export type Model3dBackendKind = 'llama-toolchest';

/** What one model makes, as its server reports it; null where it doesn't say. */
export interface Model3dCaps {
	/** The highest resolution a 3D model maker works at. */
	maxResolution: number | null;
	/** The bone names a rigging model gives. */
	boneNames: string[] | null;
}

/** One model on one server, as Settings → 3D generation keeps it. */
export type Model3dEntry = GenerationEntry<Model3dBackendKind, Model3dCaps>;

/** A finished background task's result, as Rust records it (`model_3d::task_result`). */
export interface Model3dTaskResult {
	/** What its notice says. */
	answer: string;
	/** The file it wrote. */
	path: string;
	/** "14,694 triangles, 34 bones, 6.5 MB". */
	facts: string;
	servedBy: string;
}
