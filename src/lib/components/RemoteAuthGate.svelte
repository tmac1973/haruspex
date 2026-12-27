<script lang="ts">
	import {
		authenticateRemoteToken,
		getSessionRole,
		signInWithPassword
	} from '#lib/stores/sessionRole.svelte.ts';

	let token = $state('');
	let name = $state('');
	let password = $state('');
	let submitting = $state(false);
	/** A token or invite code instead of a name and password. */
	let useToken = $state(false);
	let role = $derived(getSessionRole());
	/** The server has users: they sign in with a name and password. */
	let passwordForm = $derived(
		role.status === 'unauthenticated' && role.passwordLogin === true && !useToken
	);

	async function onSubmit(event: SubmitEvent): Promise<void> {
		event.preventDefault();
		submitting = true;
		try {
			const ok = passwordForm
				? await signInWithPassword(name, password)
				: await authenticateRemoteToken(token);
			// Start afresh signed in: what the page opened before (its event
			// stream, which a 401 closes for good) didn't have the cookie.
			if (ok) location.reload();
		} finally {
			submitting = false;
		}
	}
</script>

<main class="auth-gate">
	<form class="auth-card" onsubmit={onSubmit}>
		<h1>Connect to Haruspex</h1>
		{#if passwordForm}
			<p class="subtitle">Sign in to this server.</p>
			<input
				type="text"
				bind:value={name}
				placeholder="Name"
				autocomplete="username"
				autocapitalize="none"
				spellcheck="false"
				disabled={submitting}
			/>
			<input
				type="password"
				bind:value={password}
				placeholder="Password"
				autocomplete="current-password"
				disabled={submitting}
			/>
		{:else}
			<p class="subtitle">Enter your Owner access token or Guest invite code to continue.</p>
			<input
				type="password"
				bind:value={token}
				placeholder="Access token or invite code"
				autocomplete="current-password"
				disabled={submitting}
			/>
		{/if}
		{#if role.status === 'unauthenticated' && role.error}
			<p class="error" role="alert">{role.error}</p>
		{/if}
		<button
			type="submit"
			disabled={submitting || (passwordForm ? !name.trim() || !password : !token.trim())}
		>
			{submitting ? 'Connecting…' : 'Sign in'}
		</button>
		{#if role.status === 'unauthenticated' && role.passwordLogin}
			<button
				type="button"
				class="switch"
				title="A device's token, or a guest chat's invite code"
				onclick={() => (useToken = !useToken)}
			>
				{useToken ? 'Use a name and password' : 'Use a token or invite code'}
			</button>
		{/if}
	</form>
</main>

<style>
	.auth-gate {
		min-height: 100dvh;
		display: flex;
		align-items: center;
		justify-content: center;
		padding: 1.5rem;
		background: var(--bg-primary, #111318);
		color: var(--text-primary, #eef1f6);
	}
	.auth-card {
		width: 100%;
		max-width: 26rem;
		display: flex;
		flex-direction: column;
		gap: 0.9rem;
		padding: 1.75rem;
		border-radius: 12px;
		background: var(--bg-secondary, #1a1d24);
		border: 1px solid var(--border-color, #2c313c);
	}
	h1 {
		margin: 0;
		font-size: 1.25rem;
	}
	.subtitle {
		margin: 0;
		font-size: 0.9rem;
		opacity: 0.8;
	}
	input {
		padding: 0.65rem 0.85rem;
		border-radius: 8px;
		border: 1px solid var(--border-color, #2c313c);
		background: var(--bg-primary, #111318);
		color: inherit;
	}
	.error {
		margin: 0;
		color: #f87171;
		font-size: 0.875rem;
	}
	button {
		padding: 0.65rem 1rem;
		border-radius: 8px;
		border: none;
		background: var(--accent, #4f86f7);
		color: #fff;
		font-weight: 600;
		cursor: pointer;
	}
	button.switch {
		background: none;
		color: inherit;
		font-weight: 400;
		font-size: 0.85rem;
		opacity: 0.75;
		padding: 0.25rem;
	}
	button:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}
</style>
