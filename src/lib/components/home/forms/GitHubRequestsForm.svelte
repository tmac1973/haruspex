<script lang="ts">
	/** Add card → GitHub requests: a GitHub requests job's repos and daily limit, and its backup check. */
	import JobCardForm from '#lib/components/home/forms/JobCardForm.svelte';
	import { gitHubRequestsJobType } from '#lib/agent/jobs/types/github-requests/definition.ts';
	import type { CardFormProps } from '#lib/home/cardTypes.ts';

	let props: CardFormProps = $props();
</script>

<JobCardForm {...props} title="GitHub requests" jobType={gitHubRequestsJobType} />
