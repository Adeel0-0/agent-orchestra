# Go tests to match in Rust

Generated from the Go reference (`main` at `4a3bdd7`). Each Go test needs a Rust test
that checks the same behavior, or a reason, approved by the owner, why it doesn't.
Write the Rust test before the Rust code, and put its name in the **Rust test** column.

- **Go tests to match:** 378 in 19 packages
- **Table cases** (subtests run with `t.Run` on Windows): 40. Each one needs a matching Rust case.
- **Only on Linux or macOS**, so not run when this list was made on Windows: 6
- **Skipped on Windows:** 3. **Failed:** 0
- `tests/parity` is the comparison suite. It tests both programs, so it isn't ported.
- A table loop without `t.Run` counts as one test here. Check its cases when porting.

## `cmd/orchestra`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestCLIMessagesAndExitCodes` |  | pass | |
| `TestFlagsMayFollowPositionalsAndRunPassesArgsThrough` |  | pass | |
| `TestInitAndConfigErrors` |  | pass | |
| `TestLauncherFilesQuoteTheExecutablePath` |  | pass | |
| `TestShortcutCreatesAndRemovesTheLauncher` |  | pass | |
| `TestVersionCommand` |  | pass | |

## `internal/app`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestAPIDiffAgainstSavedBaseListsUntracked` |  | pass | |
| `TestAPIHostOriginTokenAndForwardingRestrictions` |  | pass | |
| `TestAPIIsolatedSessionReviewRoutes` |  | pass | |
| `TestAPIMessagesCancelAndPermissionRoutes` |  | pass | |
| `TestAPIMessagesWithImages` |  | pass | |
| `TestAPIPlayersCombinesHealthAndCatalog` |  | pass | |
| `TestAPIProjectSessionSettingsAndDiffEndpoints` |  | pass | |
| `TestAPIRunRoutes` |  | pass | |
| `TestAPIUnexpectedHandlerErrorIsServerError` |  | pass | |
| `TestAPIValidationErrorsAreCleanAndSecretsAreNotSettings` |  | pass | |
| `TestAgentConfigChangesAreDetected` |  | pass | |
| `TestAnIdleTurnIsStoppedAndFailsTheRun` |  | pass | |
| `TestAttachmentsAreCheckedStoredAndServedByName` |  | pass | |
| `TestAttachmentsRejectWrongTypesSizesAndCounts` |  | pass | |
| `TestCancelRunStopsTheRunningTurn` |  | pass | |
| `TestCleanupThatCannotBeSavedKeepsTheProjectBlocked` |  | pass | |
| `TestCommitRefusesANestedRepositoryTheAgentCreated` |  | pass | |
| `TestCommitThenMergeBackClosesTheSession` |  | pass | |
| `TestConfirmIsRefusedWhileAStuckAgentIsStillRunning` |  | pass | |
| `TestConfirmIsRefusedWhileVerifyRuns` |  | pass | |
| `TestCrashDuringCleanupKeepsTheProjectBlocked` |  | pass | |
| `TestCrashDuringVerifyKeepsTheFolderBlocked` |  | pass | |
| `TestDelayedConfirmationCannotReleaseANewTurn` |  | pass | |
| `TestDiscardNeedsConfirmationAndRemovesWorktreeAndBranch` |  | pass | |
| `TestDiscardStillWorksAfterTheGitLinkWasForged` |  | pass | |
| `TestEveryTurnEndingStaysBlockedUntilCleanupIsSaved` | 4 | pass | |
| `TestFallbackIsRefusedAfterAgentConfigChanges` |  | pass | |
| `TestForgedGitLinkInWorktreeIsRefused` |  | pass | |
| `TestGitDiffDrainsLargeOutputAndReportsExplicitCap` |  | pass | |
| `TestGitErrorsHideCredentialsInURLs` |  | pass | |
| `TestImagesAreNotStoredWhenTheSessionIsBusy` |  | pass | |
| `TestIsolatedSessionsGetSeparateWorktreesOutsideTheProject` |  | pass | |
| `TestIsolatedSessionsRunTurnsInParallelWithoutTouchingEachOther` |  | pass | |
| `TestKeepClosesEverySessionOnTheLosingWorktreeAndCannotRunTwice` |  | pass | |
| `TestLauncherRunUIOpensBrowserWithBootstrapURL` |  | pass | |
| `TestLauncherRuntimeOwnsServerAndNonceNeverContainsAPIToken` |  | pass | |
| `TestLauncherServePrintsURLAndTokenAndServesAPIOnly` |  | pass | |
| `TestLauncherSocketIsRandomPortAndIPv4Loopback` |  | pass | |
| `TestLiveDisconnectReplayRestartAndFollowupOverRealSockets` |  | pass | |
| `TestLiveShutdownClosesSubscribersWithTryAgainLater` |  | pass | |
| `TestLiveWebSocketBoundary` |  | pass | |
| `TestMergeRefusesAWorktreeSwitchedToAnotherBranch` |  | pass | |
| `TestMergeRefusesUncommittedWorkDirtyProjectAndConflicts` |  | pass | |
| `TestOnlyOneRunAtATimePerProject` |  | pass | |
| `TestOpenPRPushesBranchAndCallsGH` |  | pass | |
| `TestParseRunRequestValidates` |  | pass | |
| `TestParseVerdictAndStopRule` |  | pass | |
| `TestPendingCleanupNeverReopensAClosedSession` | 2 | pass | |
| `TestQuotaErrorFallsOverToTheNextAgentInTheSameWorktree` |  | pass | |
| `TestRaceDoesNotCountAnEntrantWhoseCleanupFailed` |  | pass | |
| `TestRaceRunsEntrantsInParallelVerifiesAndKeepsOne` |  | pass | |
| `TestRealCLIPlayerCleanupDecidesWhetherTheProjectIsBlocked` |  | pass | |
| `TestRelayFailsWhenTheReviewersCleanupFails` |  | pass | |
| `TestRelayLoopsUntilTheReviewerApproves` |  | pass | |
| `TestRelayRefusesToStartTheReviewerAfterAgentConfigChanges` |  | pass | |
| `TestRelayStopsAfterMaxRoundsWithoutApproval` |  | pass | |
| `TestReviewActionsNeedAnIdleIsolatedSession` |  | pass | |
| `TestReviewActionsNeverRunHooksTheAgentWrote` |  | pass | |
| `TestReviewHoldsResolveALinkedDataFolder` |  | pass | |
| `TestReviewPromptStaysUnderThePromptLimit` |  | pass | |
| `TestReviewStateReportsBranchAheadAndDirty` |  | pass | |
| `TestSamePathTreatsShortAndLongWindowsNamesAsOne` |  | skip (windows only) | |
| `TestSearchIsBoundedSafeAndCancellable` |  | pass | |
| `TestSearchSessionsFindsTitlesPromptsAndAssistantText` |  | pass | |
| `TestSessionCancelImmediatelyReleasesWriterAndCanRestart` |  | pass | |
| `TestSessionCancelIsBoundedWhenTheAgentNeverReturns` |  | pass | |
| `TestSessionCleanupFailureBlocksProjectUntilExplicitConfirmation` |  | pass | |
| `TestSessionCloseCancelsRunningTurnsAndRefusesNewOnes` |  | pass | |
| `TestSessionCompletedPlayerIsEvictedAndReconstructedForNextTurn` |  | pass | |
| `TestSessionConcurrentTurnsAndSameProjectSessionsAreBlocked` |  | pass | |
| `TestSessionDisconnectReconnectReplaysAndTurnContinues` |  | pass | |
| `TestSessionErrorWithoutTerminalEventMarksSessionError` |  | pass | |
| `TestSessionHeartbeatExceptionCancelsTurnEvenIfReportingFails` |  | pass | |
| `TestSessionImmediateCancelCleanupFailureIsDurableAndBlocked` |  | pass | |
| `TestSessionInterruptedRestartRequiresStoppedProcessConfirmation` |  | pass | |
| `TestSessionLostLeaseStopsRunningTurn` |  | pass | |
| `TestSessionMissingProjectIsValidationFailureBeforePlayerStarts` |  | pass | |
| `TestSessionPermissionAndCancelAreSessionScoped` |  | pass | |
| `TestSessionPromptValidation` |  | pass | |
| `TestSessionRestartRestoresPlayerStateAndBackendID` |  | pass | |
| `TestSessionSendErrorAndPanicBecomeTurnFailures` | 2 | pass | |
| `TestSessionSlowSubscriberCannotStallTurnAndCanReplay` |  | pass | |
| `TestSessionSubscribeRejectsOffsetsBeyondJournal` |  | pass | |
| `TestSessionUnchangedHistoryDoesNotSnapshotEachTextDelta` |  | pass | |
| `TestStoreEventsStateAndReplayOffsetAreDurable` |  | pass | |
| `TestStoreInvalidPathsIDsAndAgentsAreRejected` |  | pass | |
| `TestStorePartialTranscriptMirrorIsRepairedFromJournal` |  | pass | |
| `TestStoreProjectDedupAndSessionSurviveReopen` |  | pass | |
| `TestStoreRestartMarksRunningSessionInterruptedOnce` |  | pass | |
| `TestStoreSecondServerOnSameDataDirIsRefused` |  | pass | |
| `TestStoreSettingsRejectUnknownKeysAndNeverAcceptSecrets` |  | pass | |
| `TestStoreStartupKeepsCompleteTranscriptFileUntouched` |  | pass | |
| `TestStoreTerminalEventAndStatusAreAtomicAcrossRestart` |  | pass | |
| `TestUIBootstrapNoncesAreBoundedAndOldestIsEvicted` |  | pass | |
| `TestUIConcurrentNonceExchangeHasExactlyOneWinner` |  | pass | |
| `TestUIExpiredNonceAndQueryTokenCannotAuthenticate` |  | pass | |
| `TestUIForeignOriginAndOversizedExchangeCannotConsumeNonce` |  | pass | |
| `TestUIMissingAssetsAreRefused` |  | pass | |
| `TestUINativePickerRequiresAPIAuth` |  | pass | |
| `TestUINonceIsSingleUseAndRequiresExactOrigin` |  | pass | |
| `TestUIStaticShellIsPublicButNeverContainsLaunchToken` |  | pass | |
| `TestUnsavedCleanupFailureStillBlocksAndCanBeConfirmed` | 2 | pass | |
| `TestVerdictMustBeTheLastLineOutsideCode` |  | pass | |
| `TestVerifyCleanupFailureKeepsTheWriterLock` |  | pass | |
| `TestVerifyCleanupThatCannotBeSavedKeepsTheBlock` |  | pass | |
| `TestVerifyRunsProjectCommandInSessionFolderAndPublishesResult` |  | pass | |
| `TestVerifyStopsWhatItsCommandLeftRunning` |  | not run (!windows) | |
| `TestVerifyThatCannotConfirmCleanupBlocksTheSession` |  | pass | |
| `TestVerifyThatCannotSaveItsCleanupRecordDoesNotRun` |  | pass | |
| `TestWebSocketUnauthenticatedOrCrossOriginIsRejectedBeforeAccept` |  | pass | |

## `internal/bus`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestBadLinesAreSkipped` |  | pass | |
| `TestCorruptOrMissingLockMeansUnlocked` |  | pass | |
| `TestEmitAndReadEvents` |  | pass | |
| `TestExpiredLockCanBeTakenAndHeartbeatExtends` |  | pass | |
| `TestLockHasOneOwnerWhenProcessesRace` |  | pass | |
| `TestLockRaceStress` |  | pass | |
| `TestReadFromAcceptsCRLFAndRestartsAfterTruncation` |  | pass | |
| `TestReadFromLeavesHalfWrittenLineForNextRead` |  | pass | |
| `TestSameAgentRefreshesLeaseAndForceOverrides` |  | pass | |
| `TestSingleWriterRules` |  | pass | |

## `internal/chat`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestACancelledTurnNeverAcceptsAPermission` |  | pass | |
| `TestAuthErrorShowsFix` |  | pass | |
| `TestColorWrapsText` |  | pass | |
| `TestCtrlCReturnsWhenTheAgentNeverStops` |  | pass | |
| `TestCtrlCReturnsWhenTheTerminalIsBlocked` |  | pass | |
| `TestCtrlCStopsTheTurnThenExitsAtThePrompt` |  | pass | |
| `TestFailedCleanupEndsTheConversation` |  | pass | |
| `TestFailedCleanupFailsAOneShotTurn` |  | pass | |
| `TestInteractiveApproval` |  | pass | |
| `TestInteractiveConversation` |  | pass | |
| `TestInteractiveEOFExits` |  | pass | |
| `TestJSONModePrintsEventsAndDeniesApprovals` |  | pass | |
| `TestLongOutsidePathKeepsTheFileName` |  | pass | |
| `TestMultiLineCommandStaysOnOneLine` |  | pass | |
| `TestNonInteractiveApprovalDenies` |  | pass | |
| `TestNotReadyAndUnknownAgent` |  | pass | |
| `TestOneShotChat` |  | pass | |
| `TestOneShotCtrlCExits130` |  | pass | |
| `TestOneShotErrorExitsOne` |  | pass | |
| `TestOneShotPromptFromStdin` |  | pass | |
| `TestRealRegistryRejectsBadPermission` |  | pass | |
| `TestRendersATurnWithoutColor` |  | pass | |
| `TestTextThenToolBreaksTheLineAndUsageLine` |  | pass | |
| `TestToolOutputShowsTheLastFourLines` |  | pass | |
| `TestToolPathsAreRelativeToTheProject` |  | pass | |
| `TestToolSummaryFallbacks` |  | pass | |

## `internal/config`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestDefaultsMatchPython` |  | pass | |
| `TestDotOrchestraConfigIsFoundLast` |  | pass | |
| `TestMalformedJSONFailsInsteadOfUsingDefaults` |  | pass | |
| `TestNoConfigFileUsesDefaultsAtRoot` |  | pass | |
| `TestNonObjectAndWrongTypesFail` |  | pass | |
| `TestOmittedKeysKeepDefaultsAndUnknownKeysAreIgnored` |  | pass | |
| `TestSaveWritesPythonStyleJSONThatLoadsBack` |  | pass | |
| `TestWorkspaceRootIsResolvedAgainstTheSearchedFolder` |  | pass | |
| `TestYAMLConfigFailsClearly` |  | pass | |

## `internal/daemon`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestCoordinationFileReleaseIsNeverShipped` |  | pass | |
| `TestDirtyTreeWithoutHandoffRunsNothing` |  | pass | |
| `TestFailedVerificationIsNotRetriedEveryTick` |  | pass | |
| `TestFirstStartDoesNotReplayOldHandoffs` |  | pass | |
| `TestHandoffSentWhileDaemonDownRunsOnRestart` |  | pass | |
| `TestHandoffSkippedWhenAnotherWriterClaimedFirst` |  | pass | |
| `TestOnErrorCommandRunsOnce` |  | pass | |
| `TestPausedHandoffIsNeverCommitted` |  | pass | |
| `TestPostSyncCommandIsSkippedAfterASyncFailure` |  | pass | |
| `TestRebaseConflictIsAbortedAndNothingIsPushed` |  | pass | |
| `TestReleasePayloadCarriesTheReleasedLock` |  | pass | |
| `TestShippableHandoffRunsPipelineOnceUnderDaemonLock` |  | pass | |
| `TestSuccessfulHandoffPushesMainAndFastForwardsSyncBranch` |  | pass | |
| `TestWrongBranchCheckedOutCommitsNothing` |  | pass | |

## `internal/gitsync`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestParsePorcelainZKeepsFirstCharacterAndHandlesRenames` |  | pass | |
| `TestStatusAgainstARealRepository` |  | pass | |

## `internal/model`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestEventIDsAndRandomHex` |  | pass | |
| `TestHandoffFromDictDefaults` |  | pass | |
| `TestNowIsUnixSecondsWithAFraction` |  | pass | |
| `TestParseEventDefaultsAndErrors` | 17 | pass | |
| `TestParseEventTypeKeepsOnlyKnownTypes` |  | pass | |
| `TestPyFloatAndLockExpiry` |  | pass | |
| `TestPyStrFormatsLikePython` |  | pass | |
| `TestStateValuesAreTheOnDiskStrings` |  | pass | |

## `internal/openrouter`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestApprovedCommandStreamsOutput` |  | pass | |
| `TestAskModeWritePausesUntilApproved` |  | pass | |
| `TestBadToolAndEscapeAreToolFailuresNotTurnCrashes` |  | pass | |
| `TestCancelDuringCommandKillsItAndRecordsCancellation` |  | pass | |
| `TestCancelDuringModelCatalog` |  | pass | |
| `TestCancelDuringRetryBackoffPreventsSecondRequest` |  | pass | |
| `TestCancelPendingPermissionPreservesValidFollowupHistory` |  | pass | |
| `TestCatalogFiltersToolsAndStreamPostsContract` |  | pass | |
| `TestCatalogIsCachedAcrossNewClients` |  | pass | |
| `TestCatalogOutputLimitIsUsedInsteadOf2048` |  | pass | |
| `TestClientReadsKeyFromKeyringLazily` |  | pass | |
| `TestConcurrentRequestIsRefused` |  | pass | |
| `TestConcurrentSendIsRefused` |  | pass | |
| `TestContextEstimateUsesReportedPromptTokens` |  | pass | |
| `TestContextIncludesProjectInstructions` |  | pass | |
| `TestCredentialsUseKeyringNames` |  | pass | |
| `TestDecodeBlobFallsBackToUTF8` |  | pass (windows only) | |
| `TestDeniedCommandReturnsResultToModelWithoutExecution` |  | pass | |
| `TestExternalCancelStopsConsumptionDuringIdleRead` |  | pass | |
| `TestFailedCommandCleanupEndsTheTurnAndIsReported` |  | pass | |
| `TestFragmentedCallsEditThenFollowupWithUsage` |  | pass | |
| `TestHTTPErrorExplainsReasonAndRedactsActualKey` |  | pass | |
| `TestHiddenPromptRefusesNonTerminal` |  | pass | |
| `TestIdleReadTimeoutFailsTheStream` |  | pass | |
| `TestImagesStayReferencesInHistoryAndBecomeDataURLsInRequests` |  | pass | |
| `TestLargeInstructionFilesFitFresh32kContext` |  | pass | |
| `TestLengthRecoveryDiscardsPartialToolsThenAcceptsSmallerWrite` |  | pass | |
| `TestMalformedNestedStreamBecomesNormalizedError` |  | pass | |
| `TestMalformedToolArgumentsAreToolFailures` |  | pass | |
| `TestMissingKeyFailsBeforeNetwork` |  | pass | |
| `TestMissingModelInCatalogIsTurnError` |  | pass | |
| `TestMissingOrDuplicateCallIdentityIsRejected` |  | pass | |
| `TestOldTurnsSummarizedWithoutBreakingToolGroups` |  | pass | |
| `TestOnlyStoredAttachmentsAreEverRead` |  | pass | |
| `TestOnlyTheLatestImagesAreSentAgain` |  | pass | |
| `TestPermissionAnsweredFromAnotherGoroutine` |  | pass | |
| `TestPersistedSnapshotRestoresHistoryUsageWithoutCredentials` |  | pass | |
| `TestPromptMeasurementSurvivesPlayerEvictionAndRestore` |  | pass | |
| `TestPyDumpsMatchesPythonJSON` |  | pass | |
| `TestReasoningDetailsAreMergedIntoHistory` |  | pass | |
| `TestRedactAndRetryAfter` |  | pass | |
| `TestRedirectIsRefused` |  | pass | |
| `TestRestoreRejectsInvalidState` |  | pass | |
| `TestRestoreRepairsUnansweredToolsWithoutReexecuting` |  | pass | |
| `TestResumeIsExplicitlyUnsupportedUntilSessionStorage` |  | pass | |
| `TestRetriesTransientHTTPOnlyBeforeAnyStreamedChunk` |  | pass | |
| `TestSSECommentsMultilineUsageAndDone` |  | pass | |
| `TestSSEMidstreamErrorIsNotSuccess` |  | pass | |
| `TestSSETruncatedOrInvalidStreamIsError` |  | pass | |
| `TestSaveKeyInteractive` |  | pass | |
| `TestStepLimitFinishesWithError` |  | pass | |
| `TestStreamFailureDoesNotExecutePartialToolCall` |  | pass | |
| `TestSummariesNeverCarryLocalImagePaths` |  | pass | |
| `TestSummaryAlsoRespectsSmallModelOutputCeiling` |  | pass | |
| `TestWindowsVaultReadsPythonCompoundTargetAndKeepsOtherUser` |  | pass (windows only) | |
| `TestWindowsVaultUsesPythonKeyringLayout` |  | pass (windows only) | |

## `internal/players`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestAntigravityCancelledEnvelope` |  | pass | |
| `TestAntigravityCommandAndEditTurn` |  | pass | |
| `TestAntigravityDeniedCommandIsExplainedNotSilent` |  | pass | |
| `TestAntigravityErrorEnvelope` |  | pass | |
| `TestAntigravityReplyKeepsTheDoneTail` |  | pass | |
| `TestAntigravityWriteFileReportsAChangedFile` |  | pass | |
| `TestAwaitSendOnlyLimitsACancelledSend` |  | pass | |
| `TestBadPermissionRejected` |  | pass | |
| `TestCLIIsStoppedWhenItsOutputCannotBeRead` |  | pass | |
| `TestCLIPlayerCleanupSucceedsForRealProcesses` |  | pass | |
| `TestCLIPlayerReportsFailedCleanupHoweverTheTurnEnds` | 4 | pass | |
| `TestClaudeAndAntigravityPermissions` |  | pass | |
| `TestClaudeEditToolReportsChangedFile` |  | pass | |
| `TestClaudeErrorResult` |  | pass | |
| `TestClaudeSendsImagesAsOneStreamJSONMessage` |  | pass | |
| `TestClaudeToolTurn` |  | pass | |
| `TestClaudeWriteThatCreatesAFileIsAnAdd` |  | pass | |
| `TestCodexAppApprovalIdsDifferBetweenTurns` |  | pass | |
| `TestCodexAppAsksBeforeACommandAndRunsItWhenAllowed` |  | pass | |
| `TestCodexAppCancelEndsTheTurnEvenIfCodexStopsReading` |  | pass | |
| `TestCodexAppCancelInterruptsTheTurn` |  | pass | |
| `TestCodexAppDeclinedChangeAndFileEvents` |  | pass | |
| `TestCodexAppDeclinesWriteAccessOutsideTheProject` |  | pass | |
| `TestCodexAppFailedTurnAndEarlyExitBecomeErrors` |  | pass | |
| `TestCodexAppRefusesToRunWhenCodexIgnoresThePermissions` |  | pass | |
| `TestCodexAppRefusesUnsupportedServerRequests` |  | pass | |
| `TestCodexAppReportsFailedCleanup` |  | pass | |
| `TestCodexAppResumesTheThreadInReadOnlyMode` |  | pass | |
| `TestCodexAppSendsImagesAsLocalImageInput` |  | pass | |
| `TestCodexEditTurn` |  | pass | |
| `TestCodexErrorTurnReportsOnceAndKeepsWarningAsNotice` |  | pass | |
| `TestCodexNewAndResumeCommands` |  | pass | |
| `TestCodexResumeTurn` |  | pass | |
| `TestDisplayCommandUnwrapsShells` |  | pass | |
| `TestPlayerCancelKillsTheWholeTree` |  | pass | |
| `TestPlayerCrashWithoutTurnEndStillCompletes` |  | pass | |
| `TestPlayerFullTurnAndSessionID` |  | pass | |
| `TestPlayerMissingCommandCompletesWithError` |  | pass | |
| `TestPlayerStdinRoundTripWithShellCharacters` |  | pass | |
| `TestSessionIDsThatReachArgvMustBePlain` |  | pass | |
| `TestWhichPlayersAcceptImages` |  | pass | |

## `internal/policy`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestCompleteAfterLeaseExpiredDoesNotShip` |  | pass | |
| `TestCompleteFromAnotherAgentDoesNotShip` |  | pass | |
| `TestCompleteFromTheLockHolderShips` |  | pass | |
| `TestCompleteWithoutAHeldLockDoesNotShip` |  | pass | |
| `TestFailedNeverShips` |  | pass | |
| `TestLockMissingExpiryDoesNotShip` |  | pass | |
| `TestPausedNeverShips` |  | pass | |
| `TestUnknownStatusNeverShips` |  | pass | |

## `internal/proctree`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestConfirmGivesUpAndKeepsTheCause` |  | pass | |
| `TestConfirmRetriesUntilTheTreeIsGone` |  | pass | |
| `TestKillGroupConfirmsAStoppedGroup` |  | not run (!windows) | |
| `TestKillGroupNeedsAGoneGroupNotJustASentSignal` |  | not run (!windows) | |
| `TestKillGroupRefusesUnsafeGroups` |  | not run (!windows) | |
| `TestKillJobCountsAndStopsALiveProcess` |  | pass (windows only) | |
| `TestKillJobNeedsAUsableJob` |  | pass (windows only) | |
| `TestKillJobNeedsAnEmptyJobNotJustASuccessfulKill` |  | pass (windows only) | |
| `TestOnlyZombiesTellsDeadFromRunning` |  | not run (linux) | |
| `TestParseStatHandlesOddCommandNames` |  | not run (linux) | |
| `TestReapIsBoundedAndIgnoresTheExitError` |  | pass | |

## `internal/pyjson`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestAstralCharacterBecomesSurrogatePair` |  | pass | |
| `TestEscapedQuotesInsideStringsAreLeftAlone` |  | pass | |
| `TestMarshalIndentKeepsColonSpaceAndEscapes` |  | pass | |
| `TestMarshalMatchesPythonDumps` |  | pass | |

## `internal/registry`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestCheckHealthOverride` |  | pass | |
| `TestCheckNotInstalled` |  | pass | |
| `TestCheckWithFakeCLI` |  | pass | |
| `TestGetUnknown` |  | pass | |
| `TestLoggedInParsesClaudeJSON` |  | pass | |
| `TestPlayersInPythonOrder` |  | pass | |
| `TestReady` |  | pass | |
| `TestVersionLineIgnoresTheCleanupNote` |  | pass | |

## `internal/runner`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestArgsCommandExitCodeAndStderr` |  | pass | |
| `TestKillAfterNormalExitEndsLeftoverProcesses` |  | pass | |
| `TestKillConfirmsANormalStopAndALeftover` |  | pass | |
| `TestKillReturnsWhenTheProcessCannotBeStopped` |  | pass | |
| `TestKillThatPanicsIsNeverClean` |  | pass | |
| `TestParsedJSONTakesLastObjectLine` |  | pass | |
| `TestPayloadKeepsTheLast64KB` |  | pass | |
| `TestRunEndsWhatTheCommandLeftRunning` |  | pass | |
| `TestRunScriptUsesPythonForPyFiles` |  | pass | |
| `TestShellStringCommand` |  | pass | |
| `TestShellStringWithSeveralQuotedParts` |  | pass | |
| `TestStartFailureIsAResultNotAPanic` |  | pass | |
| `TestStdinIsReleasedWhenTheProcessCannotBeStopped` |  | pass | |
| `TestStreamInteractiveStdinCarriesAConversation` |  | pass | |
| `TestStreamKillEndsTheWholeTree` |  | pass | |
| `TestStreamMissingCommand` |  | pass | |
| `TestStreamReadsLinesAndStdin` |  | pass | |
| `TestStreamRefusesUnsafeArgumentsToCmdShims` |  | pass | |
| `TestTimeoutKillsGrandchildrenOfAShellCommand` |  | pass | |
| `TestTimeoutResult` |  | pass | |
| `TestUnconfirmedCleanupIsNeverASuccess` | 4 | pass | |
| `TestWaitIsLimitedOnlyAfterTheCommandWasStopped` |  | pass | |

## `internal/tools`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestAmbiguousEditChangesNothing` |  | pass | |
| `TestBadArgumentsAndLargeReadsAreBounded` |  | pass | |
| `TestBinaryAndOversizeFilesAreRefused` |  | pass | |
| `TestCancelDoesNotDeadlockWhileOutputIsStreaming` |  | pass | |
| `TestCleanupSucceedsAfterOrdinaryCommands` |  | pass | |
| `TestCommandRunsInProjectAndCapsOutput` |  | pass | |
| `TestCommandTimeoutOverrideIsBounded` |  | pass | |
| `TestDanglingJunctionsCannotRedirectWritesOutside` |  | pass | |
| `TestDanglingSymlinkCannotWriteOutside` |  | skip | |
| `TestEveryStopProblemCountsAsFailedCleanup` | 2 | pass | |
| `TestFailedCleanupIsKeptWhenOutputHandlingPanics` |  | pass | |
| `TestFailedCleanupIsReportedHoweverTheCommandEnds` | 3 | pass | |
| `TestFnmatchSets` |  | pass | |
| `TestGlobStarIsOneSegmentAndDoubleStarIncludesRoot` |  | pass | |
| `TestHardlinkAliasCannotModifyProtectedMetadata` |  | pass | |
| `TestJunctionEscapeIsRefusedWithoutSymlinkPrivileges` |  | pass | |
| `TestMaximalSubpartReplacement` |  | pass | |
| `TestNonZeroExitIsFailure` |  | pass | |
| `TestOutputStreamsBeforeCommandFinishesAndCancelKills` |  | pass | |
| `TestPolicyModesGateWritesAndCommands` |  | pass | |
| `TestReadFileLineRanges` |  | pass | |
| `TestSchemasAreFreshAndComplete` |  | pass | |
| `TestSearchCapIsVisibleEvenWithoutMatches` |  | pass | |
| `TestSecretLookingVariablesAreHidden` |  | pass | |
| `TestShellEnvironmentExcludesSecretSuffixes` |  | pass | |
| `TestSplitLinesMatchesPython` |  | pass | |
| `TestStopReturnsWhenTheCommandCannotBeStopped` |  | pass | |
| `TestSymlinkEscapeIsNotReadOrSearched` |  | skip | |
| `TestTimeoutKillsDescendantAfterParentHasExited` |  | pass | |
| `TestTimeoutReturnsFailure` |  | pass | |
| `TestTraversalAndAbsoluteEscapeAreRejected` |  | pass | |
| `TestUnicodeOutputIsUTF8` |  | pass | |
| `TestWindowsDevicesAndStreamPathsAreRefused` |  | pass | |
| `TestWriteReadEditAndFind` |  | pass | |
| `TestWriteReportsAddThenUpdate` |  | pass | |
| `TestWritesCannotModifyGitOrOrchestraMetadata` |  | pass | |

## `internal/watcher`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestReportsChangedFilesAfterDebounceAndSkipsIgnored` |  | pass | |
| `TestShouldIgnoreMatchesPythonRules` |  | pass | |
| `TestTranslateCharacterClasses` |  | pass | |

## `internal/webui`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestBuiltUIIsEmbeddedWithEveryAssetItLoads` |  | pass | |

## `tools/release`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestArtifactNames` |  | pass | |
| `TestChecksumFileListsEveryArtifact` |  | pass | |
| `TestVersionsMustBeTags` |  | pass | |

## Skipped on Windows

- `internal/tools`: `TestSymlinkEscapeIsNotReadOrSearched`
- `internal/tools`: `TestDanglingSymlinkCannotWriteOutside`
- `internal/app`: `TestSamePathTreatsShortAndLongWindowsNamesAsOne`
