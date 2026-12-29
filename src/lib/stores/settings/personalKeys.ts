/**
 * The settings each user of a server has for themselves (`settings::personal`
 * in core, which this list matches): their look, their prompts and step
 * limits, memory, skills and voice. A user without the Settings scope may
 * change only these; one who never set a key sees the server's value.
 */
export const PERSONAL_KEYS: ReadonlySet<string> = new Set<string>([
	'responseFormat',
	'includeImages',
	'theme',
	'accentColor',
	'uiScale',
	'dismissedStartupNotice',
	'leanNoticeShown',
	'homeTab',
	'homeSeeded',
	'notebooksTab',
	'notebooks',
	'chatMaxIterations',
	'chatMaxIterationsEnabled',
	'stepLimitsMigrated',
	'chatDefaultWorkingDir',
	'chatSidebarWidth',
	'jobsSidebarWidth',
	'customSystemPrompt',
	'thinkingEnabled',
	'reasoningEffort',
	'reasoningEffortDefaulted',
	'integrations',
	'memoryEnabled',
	'memoryConfirmWrites',
	'ttsVoice',
	'audioOutputDevice',
	'audioInputDevice',
	'speechLanguage',
	'conversationVoice',
	'conversationReadAll',
	'codeCustomSystemPrompt',
	'skills',
	'codeHelpers',
	'codeMaxIterations',
	'codeMaxIterationsEnabled',
	'codeLastRoot',
	'codeLastWslDistro',
	'codeNewWorktree',
	'codeProjectsFolder',
	'codeProjectsWslDistro',
	'codeNewSessionMode',
	'codeLastDeploy',
	'codeLastTemplate',
	'codeSidebarWidth',
	'codeSidebarOpen'
]);

/** `section`'s keys that a user keeps for themselves. */
export function personalPart(section: Record<string, unknown>): Record<string, unknown> {
	return Object.fromEntries(Object.entries(section).filter(([key]) => PERSONAL_KEYS.has(key)));
}
