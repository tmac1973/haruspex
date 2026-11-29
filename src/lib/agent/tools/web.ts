import { invoke } from '@tauri-apps/api/core';
import { errMessage, isAbortError } from '#lib/utils/error.ts';
import { type ChatMessage } from '#lib/api.ts';
import { detectPaywall } from '#lib/agent/paywall.ts';
import { getSettings, DEFAULT_SEARXNG_URL, getSearchProxy } from '#lib/stores/settings.ts';
import type { ImageSearchResult } from '#lib/ipc/gen/ImageSearchResult.ts';
import type { FetchedPage } from '#lib/ipc/gen/FetchedPage.ts';
import type { PageImage } from '#lib/ipc/gen/PageImage.ts';
import type { SearchResult } from '#lib/ipc/gen/SearchResult.ts';
import {
	labelArg,
	proxyFetch,
	runSubAgent,
	toolInvokeError,
	ensureUrlScheme
} from '#lib/agent/tools/_helpers.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import {
	cutPage,
	fetchCutNote,
	fetchLinks,
	fetchUrlBudget,
	researchBudget,
	researchLinks,
	researchNote,
	selectJsonFields
} from '#lib/agent/tools/_webPage.ts';
import { fetchResult, toolError, toolResult, type ToolExecOutput } from '#lib/agent/tools/types.ts';

const RESEARCH_AGENT_MAX_TOKENS = 3072;
const NOTHING_FOUND = 'No relevant information found on this page.';

/**
 * Ready-to-paste markdown appended to an `image_search` result.
 *
 * Observed 2026-08-30 on Qwen 3.6 35B: the model searched for images, received
 * the results, and then wrote a perfectly good answer containing none of them.
 * This is the same failure the README documents for file writes — after a tool
 * call, a model strongly prefers ending its turn with prose rather than one
 * more structured act — and a rule in the system prompt thousands of
 * characters earlier does not reliably beat it.
 *
 * So the instruction goes next to the data, at the point of use, which is the
 * pattern the loop already uses for run_python and run_command hints. Handing
 * over finished markdown lines rather than describing the syntax removes the
 * remaining step where a model can get it wrong.
 *
 * `thumb_url` and not `url`: the full-resolution original is pointlessly large
 * for a chat bubble — a sampled Commons pair on 2026-08-30 was 1 MB against
 * 170 KB for the 960px thumbnail — and big originals would silently exceed the
 * cache's 5 MB per-image ceiling.
 */
function embedHint(results: ImageSearchResult[]): string {
	const lines = results
		.slice(0, 3)
		.map((r) => `![${r.title.replace(/^File:/, '').replace(/\.[a-z0-9]+$/i, '')}](${r.thumb_url})`)
		.join('\n');
	return (
		`\n\n[Haruspex hint] To show an image, copy one of these lines into the answer you are ` +
		`about to write, placing it just after the paragraph it illustrates:\n${lines}\n` +
		`Use at most 3, and only where a picture genuinely helps. An image you do not copy in ` +
		`is never shown to the user.`
	);
}

function paywallErrorMessage(url: string, reason: string): string {
	return (
		`Paywalled: ${url} — ${reason}. Do NOT cite any facts from this URL; ` +
		`whatever text you might see would be a teaser or login gate, not the ` +
		`real article. Search for an alternative source that is freely readable.`
	);
}

/**
 * The first of `names` the model left out or sent blank, as a tool error —
 * else null. Without it a missing `query` reaches the backend as `undefined`.
 */
function missingArg(
	tool: string,
	args: Record<string, unknown>,
	...names: string[]
): ToolExecOutput | null {
	const name = names.find((n) => typeof args[n] !== 'string' || !(args[n] as string).trim());
	return name ? toolResult(toolError(`${tool} needs a non-empty "${name}" string.`)) : null;
}

// --- Registration ---

registerTool({
	category: 'web',
	schema: {
		type: 'function',
		function: {
			name: 'web_search',
			description:
				'Search the web for current information. Use this when the user asks about recent events, facts you are unsure about, or anything that benefits from up-to-date information.',
			parameters: {
				type: 'object',
				properties: {
					query: { type: 'string', description: 'The search query' }
				},
				required: ['query']
			}
		}
	},
	displayLabel: labelArg('query'),
	async execute(args, ctx) {
		const missing = missingArg('web_search', args, 'query');
		if (missing) return missing;
		const query = args.query as string;
		try {
			const settings = getSettings();
			const results = await invoke<SearchResult[]>('proxy_search', {
				query,
				provider: settings.searchProvider,
				apiKey: settings.braveApiKey || null,
				instanceUrl: settings.searxngUrl || DEFAULT_SEARXNG_URL,
				recency: settings.searchRecency || null,
				deepResearch: ctx.deepResearch,
				proxy: getSearchProxy(),
				// Only meaningful for the 'browser' provider; ignored otherwise.
				browserPath: settings.browserPath || null
			});
			return toolResult(JSON.stringify(results));
		} catch (e) {
			return toolResult(toolInvokeError('web_search', e));
		}
	}
});

registerTool({
	category: 'web',
	schema: {
		type: 'function',
		function: {
			name: 'fetch_url',
			description:
				"Fetch a URL and return its text: a page's title, visible text and same-site links, or a JSON, XML, CSV or plain-text body as it is (APIs, feeds). Use it to see the content itself: data, code, or anything you cannot describe in advance. Long pages are cut, and the result says where. To answer one question from a page or JSON, prefer research_url with a focus: it costs far less context.",
			parameters: {
				type: 'object',
				properties: {
					url: { type: 'string', description: 'The URL to fetch' },
					fields: {
						type: 'string',
						description:
							'JSON only: comma-separated dotted paths to keep ("name,owner.login", "items.url"); arrays are picked per item.'
					}
				},
				required: ['url']
			}
		}
	},
	displayLabel: labelArg('url'),
	async execute(args, ctx) {
		const missing = missingArg('fetch_url', args, 'url');
		if (missing) return missing;
		const url = args.url as string;
		try {
			const page = await proxyFetch(url, 'fetch_url');
			const paywall = detectPaywall(url, page.text);
			if (paywall.paywalled) {
				return toolResult(paywallErrorMessage(url, paywall.reason || 'page is paywalled'));
			}
			const budget = fetchUrlBudget(ctx.backend);
			const fields = typeof args.fields === 'string' ? args.fields : '';
			const picked = fields ? selectJsonFields(page.text, fields) : null;
			// A selection is shorter than the response, so its own length is the one to report.
			const body = picked === null ? page : { ...page, text: picked, full_length: picked.length };
			const cut = cutPage(body, budget);
			const text = cut.text + fetchCutNote(cut);
			return fetchResult(
				text + fetchLinks(page, budget - text.length),
				page.hero_image ?? undefined
			);
		} catch (e) {
			// Plain text, not toolError(): the "Failed to fetch" prefix is how the
			// loop and the chat store spot an unreadable page (FETCH_FAILURE_PREFIXES).
			return toolResult(`Failed to fetch URL: ${errMessage(e)}`);
		}
	}
});

registerTool({
	category: 'web',
	usesModel: true,
	schema: {
		type: 'function',
		function: {
			name: 'research_url',
			description:
				'Read a web page through a focused research assistant that extracts only the information relevant to a specific question. Returns concise findings instead of the full page text. Preferred over fetch_url when researching across multiple sources — dramatically reduces context usage per page. To read several pages, put all their research_url calls in one response.',
			parameters: {
				type: 'object',
				properties: {
					url: { type: 'string', description: 'The URL to research' },
					focus: {
						type: 'string',
						description:
							'What information to look for on this page. Be specific — this is the question the research assistant will try to answer using only this single page.'
					}
				},
				required: ['url', 'focus']
			}
		}
	},
	displayLabel: (args) => {
		const url = (args.url as string) || '';
		const focus = (args.focus as string) || '';
		return focus ? `${url} — ${focus}` : url;
	},
	async execute(args, ctx) {
		const missing = missingArg('research_url', args, 'url', 'focus');
		if (missing) return missing;
		const url = args.url as string;
		const focus = args.focus as string;

		let page: FetchedPage;
		try {
			page = await proxyFetch(url, 'research_url');
		} catch (e) {
			return toolResult(`Failed to fetch URL: ${errMessage(e)}`);
		}
		if (!page.text || page.text.startsWith('Failed to fetch')) {
			return toolResult(page.text || `Failed to fetch URL: ${url}`);
		}
		const heroImage = page.hero_image ?? undefined;

		const paywall = detectPaywall(url, page.text);
		if (paywall.paywalled) {
			return toolResult(paywallErrorMessage(url, paywall.reason || 'page is paywalled'));
		}

		const systemPrompt =
			'You are a focused research assistant. You will be given the text of a single web page and a specific focus question. Your job is to extract from the page only the information that is relevant to the focus question, and return it as concise findings.\n\n' +
			'Rules:\n' +
			'- Quote specific facts, numbers, names, and dates verbatim from the page.\n' +
			'- Use bullet points organized by sub-topic when helpful.\n' +
			'- Do not summarize parts of the page that are not relevant to the focus.\n' +
			'- Do not invent or extrapolate — every claim must be supported by the page text.\n' +
			`- If the page contains no information relevant to the focus, reply with exactly: "${NOTHING_FOUND}"\n` +
			'- Do not add preamble, meta-commentary, or closing remarks. Output only the findings.';

		const cut = cutPage(page, researchBudget(RESEARCH_AGENT_MAX_TOKENS, ctx.backend));
		const userPrompt =
			`Focus: ${focus}\n\n` +
			`Page URL: ${url}\n\n` +
			`Page content:\n${cut.text}\n\n` +
			`Extract from the page above only the information relevant to the focus.`;

		const messages: ChatMessage[] = [
			{ role: 'system', content: systemPrompt },
			{ role: 'user', content: userPrompt }
		];

		try {
			const findings = await runSubAgent(
				messages,
				RESEARCH_AGENT_MAX_TOKENS,
				ctx.signal,
				ctx.backend,
				ctx.runInSlot
			);
			if (!findings) {
				return toolResult(`Sub-agent returned no findings for ${url}.`);
			}
			const note = researchNote(cut, findings.trim().startsWith(NOTHING_FOUND));
			const links = researchLinks(page, findings, focus);
			return fetchResult(
				`Source: ${url}\nFocus: ${focus}\n\n${findings}${note}${links}`,
				heroImage
			);
		} catch (e) {
			if (isAbortError(e)) throw e;
			return toolResult(toolInvokeError(`research_url sub-agent for ${url}`, e));
		}
	}
});

registerTool({
	category: 'web',
	schema: {
		type: 'function',
		function: {
			name: 'image_search',
			description:
				'Find free-to-use photos on Openverse, Wikimedia Commons and Wikipedia, with url, size, license and credit. Use it when the user asks for a photo or the answer is about something visual: a place, an animal, an object, a person, a building. Not for a picture the user wants made, nor software screenshots or logos. Titles can be wrong.',
			parameters: {
				type: 'object',
				properties: {
					query: {
						type: 'string',
						description:
							'What to search for. Plain English works ("Eiffel Tower at night", "red panda", "vintage motorcycle").'
					},
					max_results: {
						type: 'integer',
						minimum: 1,
						maximum: 20,
						description: 'How many results to return. Defaults to 5. Cap is 20.'
					}
				},
				required: ['query']
			}
		}
	},
	displayLabel: labelArg('query'),
	async execute(args) {
		const missing = missingArg('image_search', args, 'query');
		if (missing) return missing;
		const query = args.query as string;
		const maxResults = args.max_results as number | undefined;
		try {
			const results = await invoke<ImageSearchResult[]>('proxy_image_search', {
				query,
				maxResults: maxResults ?? null,
				proxy: getSearchProxy()
			});
			if (results.length === 0) {
				return toolResult(
					JSON.stringify({
						results: [],
						note: `No images found for "${query}". Try a broader or different query.`
					})
				);
			}
			return toolResult(JSON.stringify({ results }) + embedHint(results));
		} catch (e) {
			return toolResult(toolInvokeError('image_search', e));
		}
	}
});

registerTool({
	category: 'web',
	schema: {
		type: 'function',
		function: {
			name: 'fetch_url_images',
			description:
				'Fetch a web page and return a list of image URLs found on it (img tags, og:image, etc.). Returns up to 50 results as { src, alt, width?, height? } objects. Use this to find images on a specific page, e.g. product photos from a manufacturer site.',
			parameters: {
				type: 'object',
				properties: {
					url: {
						type: 'string',
						description: 'The URL of the page to scan for images.'
					}
				},
				required: ['url']
			}
		}
	},
	displayLabel: labelArg('url'),
	async execute(args) {
		const missing = missingArg('fetch_url_images', args, 'url');
		if (missing) return missing;
		const url = ensureUrlScheme(args.url as string);
		try {
			const images = await invoke<PageImage[]>('proxy_fetch_url_images', {
				url,
				proxy: getSearchProxy()
			});
			if (images.length === 0) {
				return toolResult(
					JSON.stringify({
						images: [],
						note: `No images found on ${url}. The page may be client-rendered or blocked.`
					})
				);
			}
			return toolResult(JSON.stringify({ images }));
		} catch (e) {
			return toolResult(toolInvokeError('fetch_url_images', e));
		}
	}
});
