<script lang="ts">
	/**
	 * Settings → 3D generation: the models `generate_3d_model` uses, then the
	 * ones `rig_3d_model` uses, each in the order they are tried. Rust runs
	 * both tools from the same lists (`host_tools::media::model_3d`).
	 */
	import Model3dList from '#lib/components/settings/Model3dList.svelte';
</script>

<Model3dList
	kind="3d"
	title="3D models"
	help="The Code tab turns a picture into a 3D model with the first model in this list that answers."
	none="None yet; making 3D models is off until you add one."
/>
<Model3dList
	kind="rig"
	title="Rigging models"
	help="The Code tab gives a 3D model a skeleton with the first model in this list that answers."
	none="None yet; rigging is off until you add one."
/>
