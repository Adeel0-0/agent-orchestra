# Go tests to match in Rust

> **History.** Rust replaced Go on 2026-12-28 and the Go code was removed. Its last version is commit
> `f85da0c` on `main`. This list shows which Rust test took over from each Go test.
> `tests/parity` is gone; what only it checked is in `tests/program/test_program.py`.

Generated from `main` at `4a3bdd7`. The 3 Go tests added by the Job Object fix (#23)
the 1 added by the `.cmd` guard fix (#24) and the 10 added by the transcript and keyring
hardening (#29) were added by hand; the Go reference is now `4b05851`. The 16 added by the
`Run` cmd guard and git option-name fix (runner, gitsync, app and daemon, 2026-12-07) were also added
by hand and are not in the counts below. So were the 13 added by the daemon lock, cursor and temp-file fix
(daemon and bus, 2026-12-08), and those of the handoff, push-address and exact-commit fixes
(#58, #59, #63, #65, #70, #72, #74 and #78; daemon, gitsync, app, runner, `cmd/orchestra` and openrouter, 2026-12-23 to 2026-12-25). Each Go test needs a Rust test
that checks the same behavior, or a reason, approved by the owner, why it doesn't.
Write the Rust test before the Rust code, and put its name in the **Rust test** column.

- **Go tests to match:** 392 in 19 packages
- **Table cases** (subtests run with `t.Run` on Windows): 40. Each one needs a matching Rust case.
- **Only on Linux or macOS**, so not run when this list was made on Windows: 7
- **Skipped on Windows:** 6. **Failed:** 0
- `tests/parity` is the comparison suite. It tests both programs, so it isn't ported.
- A table loop without `t.Run` counts as one test here. Check its cases when porting.

## `cmd/orchestra`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestCLIMessagesAndExitCodes` |  | pass | `tests/cli.rs::cli_messages_and_exit_codes` (runs the Rust program; extras with Go-measured texts: `emit_payload_errors_match_go`, `a_lease_too_large_wraps_as_in_go` (x86-64), `listen_streams_events`, `run_prints_trimmed_output_and_returns_the_exit_code`, `start_checks_the_config_first` (Windows), `start_and_listen_run_until_interrupted` (Ctrl+Break on Windows, SIGINT elsewhere), `release_warns_when_the_work_tree_cannot_be_recorded`, `a_started_program_does_not_hold_the_programs_stdout` (Windows), `windows_command_lines_split_like_go_except_doubled_quotes_inside_quotes` (Windows, approved PORTING row); `cli::tests::an_unknown_command_is_a_usage_error`, `help_prints_the_usage_on_stdout`, `command_help_is_found_anywhere_before_a_double_dash`, `usage_errors_match_go`, `commands_not_ported_parse_like_go_then_say_so` (approved PORTING row), `windows_arguments_turn_unpaired_surrogates_into_replacement_characters` (Windows), `unix_arguments_that_are_not_utf8_are_refused` (Linux, macOS; approved PORTING row); `cli::commands::tests::payloads_are_read_like_go_json_unmarshal`, `exit_codes_keep_the_low_32_bits`, `start_runs_the_daemon_until_stopped`, `start_reports_a_daemon_that_cannot_open`) |
| `TestFlagsMayFollowPositionalsAndRunPassesArgsThrough` |  | pass | `cli::args::tests::flags_may_follow_positionals_and_run_passes_args_through` (extras with Go-measured results: `defaults_apply_and_bools_start_off`, `only_an_exact_one_letter_alias_is_a_flag`, `there_is_no_abbreviation_matching`, `values_may_start_with_a_dash`, `a_double_dash_ends_the_flags`, `run_passes_everything_after_its_first_positional`, `usage_error_texts_match_go`, `ints_follow_go_atoi`, `floats_follow_go_parse_float`, `float_to_int_copies_go_on_this_processor`, `lists_are_quoted_like_python`; `cli::commands::tests::intervals_convert_like_go_and_never_panic`) |
| `TestInitAndConfigErrors` |  | pass | `tests/cli.rs::init_and_config_errors` (extra: `init_messages_match_go`) |
| `TestLauncherFilesQuoteTheExecutablePath` |  | pass | `cli::shortcut::tests::launcher_files_quote_the_executable_path` |
| `TestShortcutCreatesAndRemovesTheLauncher` |  | pass | `tests/cli.rs::shortcut_creates_and_removes_the_launcher` (extras: `cli::shortcut::tests::{the_launcher_goes_where_the_system_looks, a_folder_that_is_not_unicode_is_refused}`; the comparison suite's `TestShortcutMatches`) |
| `TestVersionCommand` |  | pass | `cli::tests::version_command` (the version text differs: pending PORTING row) |
| `TestASignalStopsTheAgentOfAChat` |  | not built | the comparison suite's `TestSignalsStopWhatIsRunning` (both real programs, Linux only); without Go: `tests/program/test_program.py`, `SignalsStopWhatIsRunning.test_one_turn` |
| `TestASignalEndsAConversation` |  | not built | `chat::tests::an_ending_signal_ends_the_conversation_after_the_turn`; the comparison suite's `TestSignalsStopWhatIsRunning` (both real programs, Linux only); without Go: `tests/program/test_program.py`, `SignalsStopWhatIsRunning.{test_a_turn_in_a_conversation, test_the_prompt}` |
| `TestAClosedOutputStopsTheAgentOfAChat` |  | not built | `chat::tests::a_closed_output_ends_the_chat`; the comparison suite's `TestAClosedOutputStopsTheAgent` (both real programs, Linux only); without Go: `tests/program/test_program.py`, `SignalsStopWhatIsRunning.test_a_closed_output_stops_the_agent` |
| `TestNohupStillWorks` |  | not built | `interrupt::tests::ignored_signals_are_read_from_the_mask`; the comparison suite's `TestNohupStillWorks` (both real programs, Linux only); without Go: `tests/program/test_program.py`, `SignalsStopWhatIsRunning.{test_nohup_still_works, test_other_ignored_signals_still_stop_the_agent}` |
| `TestASignalStopsTheAgentsOfTheServer` |  | not built | the comparison suite's `TestSignalsStopWhatIsRunning` (both real programs, Linux only); without Go: `tests/program/test_program.py`, `SignalsStopWhatIsRunning.{test_a_servers_turn, test_a_servers_verify}` |
| `TestASignalStopsTheDaemon` |  | not built | the comparison suite's `TestSignalsStopWhatIsRunning` (both real programs, Linux only); without Go: `tests/program/test_program.py`, `SignalsStopWhatIsRunning.test_the_daemons_verify` |
| `TestASignalEndsABlockedPrompt` |  | not built | `chat::tests::an_ending_signal_ends_a_blocked_prompt`; the comparison suite's `TestSignalsStopWhatIsRunning` (both real programs, Linux only); without Go: `tests/program/test_program.py`, `SignalsStopWhatIsRunning.test_a_blocked_prompt` |

## `internal/app`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestAPIDiffAgainstSavedBaseListsUntracked` |  | pass | `app::data::tests::api_diff_against_saved_base_lists_untracked` (extra: a base git doesn't know gives Go's 400) |
| `TestAPIHostOriginTokenAndForwardingRestrictions` | `app::tests::host_origin_token_and_forwarding_restrictions`, `app::tests::token_must_match_exactly_and_be_ascii`; parity `TestAppServerMatches` (PR 3A) | pass | |
| `TestAPIIsolatedSessionReviewRoutes` |  | pass | `app::review::tests::api_isolated_session_review_routes` (creating and the diff: `app::data::tests::a_git_project_gives_the_base_commit`, `app::data::tests::isolated_diff_reads_the_worktree`; extras: `discard_needs_a_real_true`, `verify_answers_at_once_and_close_waits_for_it`, `an_unknown_session_is_not_found`; parity `TestAppReviewMatches`) |
| `TestAPIMessagesCancelAndPermissionRoutes` |  | pass | `app::turns::tests::api_messages_cancel_and_permission_routes` (extras: `turn_route_bodies_are_checked_like_go`, `titles_are_the_first_line_cut_to_60_characters`); parity `TestAppTurnsMatch` |
| `TestAPIMessagesWithImages` |  | pass | `app::turns::tests::api_messages_with_images` |
| `TestAPIPlayersCombinesHealthAndCatalog` | `app::data::tests::api_players_combines_health_and_catalog`, `app::data::tests::players_catalog_is_escaped_like_go`, `app::tests::settings_round_trip_and_report_the_key` (`openrouter_key_present`) | pass | |
| `TestAPIProjectSessionSettingsAndDiffEndpoints` | `app::data::tests::api_project_session_settings_endpoints` (with the diff, PR 3D-1), `app::data::tests::a_git_project_gives_the_base_commit`, `app::tests::settings_round_trip_and_report_the_key`, `store::settings::tests::*` | pass | |
| `TestAPIRunRoutes` |  | pass | `app::runs::tests::api_run_routes`; also `TestAppRunsMatch` |
| `TestAPIUnexpectedHandlerErrorIsServerError` |  | pass | `app::tests::unexpected_handler_error_is_server_error` (closed store), `app::turns::tests::api_unexpected_handler_error_is_server_error` (a failing player factory) |
| `TestAPIValidationErrorsAreCleanAndSecretsAreNotSettings` | `app::tests::validation_errors_are_clean_and_secrets_are_not_settings`, `app::data::tests::api_validation_errors_are_clean` (projects and sessions), `app::data::tests::session_creation_errors_follow_go` | pass | |
| `TestAgentConfigChangesAreDetected` |  | pass | `app::manager::runs::prompts::tests::agent_config_changes_are_detected` (extra with Go-measured results: `agent_config_names_are_matched_like_go`) |
| `TestAnIdleTurnIsStoppedAndFailsTheRun` |  | pass | `app::manager::runs::tests::an_idle_turn_is_stopped_and_fails_the_run` (extra: `a_turn_that_keeps_reporting_is_not_idle`) |
| `TestAttachmentsAreCheckedStoredAndServedByName` | `store::attachments::tests::attachments_are_checked_stored_and_served_by_name`, `app::data::tests::attachments_are_served_by_name_only` | pass | |
| `TestAttachmentsRejectWrongTypesSizesAndCounts` | `store::attachments::tests::attachments_reject_wrong_types_sizes_and_counts`, `store::attachments::tests::one_bad_image_stores_nothing` | pass | |
| `TestCancelRunStopsTheRunningTurn` |  | pass | `app::manager::runs::tests::cancel_run_stops_the_running_turn` (extra: `closing_the_manager_cancels_its_runs`) |
| `TestCleanupThatCannotBeSavedKeepsTheProjectBlocked` |  | pass | `app::manager::tests::recovery::cleanup_that_cannot_be_saved_keeps_the_project_blocked` |
| `TestCommitRefusesANestedRepositoryTheAgentCreated` |  | pass | `app::manager::review::tests::commit_refuses_a_nested_repository_the_agent_created` |
| `TestCommitThenMergeBackClosesTheSession` |  | pass | `app::manager::review::tests::commit_then_merge_back_closes_the_session` |
| `TestConfirmIsRefusedWhileAStuckAgentIsStillRunning` |  | pass | `app::manager::tests::a_stuck_send_blocks_the_session_until_it_returns` |
| `TestConfirmIsRefusedWhileVerifyRuns` |  | pass | `app::manager::verify::tests::confirm_is_refused_while_verify_runs` |
| `TestCrashDuringCleanupKeepsTheProjectBlocked` |  | pass | `app::manager::tests::recovery::crash_during_cleanup_keeps_the_project_blocked` |
| `TestCrashDuringVerifyKeepsTheFolderBlocked` |  | pass | `app::manager::verify::tests::crash_during_verify_keeps_the_folder_blocked` |
| `TestDelayedConfirmationCannotReleaseANewTurn` |  | pass | `app::manager::tests::recovery::delayed_confirmation_cannot_release_a_new_turn` |
| `TestDiscardNeedsConfirmationAndRemovesWorktreeAndBranch` |  | pass | `app::manager::review::tests::discard_needs_confirmation_and_removes_worktree_and_branch` |
| `TestDiscardStillWorksAfterTheGitLinkWasForged` |  | pass | `app::manager::review::tests::discard_still_works_after_the_git_link_was_forged` (and `app::worktree::tests::remove_worktree_reports_or_deletes_a_damaged_folder`) |
| `TestEveryTurnEndingStaysBlockedUntilCleanupIsSaved` | 4 | pass | `store::tests::every_turn_ending_stays_blocked_until_cleanup_is_saved` (all 4 cases) |
| `TestFallbackIsRefusedAfterAgentConfigChanges` |  | pass | `app::manager::runs::tests::fallback_is_refused_after_agent_config_changes` |
| `TestForgedGitLinkInWorktreeIsRefused` |  | pass | `app::manager::review::tests::forged_git_link_in_worktree_is_refused` (and `app::data::tests::diff_refuses_a_forged_git_link`, `app::worktree::tests::session_repo_refuses_a_changed_link`) |
| `TestGitDiffDrainsLargeOutputAndReportsExplicitCap` |  | pass | `app::gitrun::tests::git_diff_drains_large_output_and_reports_explicit_cap`, `app::gitread::tests::real_git_output_is_capped_and_truncated` |
| `TestGitErrorsHideCredentialsInURLs` |  | pass | `app::gitrun::tests::git_errors_hide_credentials_in_urls` (more inputs run through Go's regexp; extras: `errors_show_the_last_line_git_printed`, `durations_read_like_go`, `git_run_never_runs_hooks`, `git_run_returns_output_or_the_last_error_line`, `git_run_times_out_as_a_conflict`) |
| `TestGitAndGhShimsStillRunWithPlainArguments` |  | pass (windows only) | `app::gh::tests::shims::git_and_gh_shims_still_run_with_plain_arguments` |
| `TestGitReadRefusesUnsafeArgumentToGitShim` |  | pass (windows only) | `app::gh::tests::shims::git_read_refuses_unsafe_argument_to_git_shim` |
| `TestGitShimInAFolderWithCmdMetacharactersIsRefused` |  | pass (windows only) | `app::gh::tests::shims::git_shim_in_a_folder_with_cmd_metacharacters_is_refused` |
| `TestGitRunRefusesUnsafeCommitMessageToGitShim` |  | pass (windows only) | `app::gh::tests::shims::git_run_refuses_unsafe_commit_message_to_git_shim` |
| `TestRunGHRefusesUnsafePRTitleToGhShim` |  | pass (windows only) | `app::gh::tests::shims::run_gh_refuses_unsafe_pr_title_to_gh_shim` (extras: `app::gh::tests::a_missing_gh_is_a_bad_request`, `gh_runs_in_the_folder_without_prompts`, `a_failing_gh_shows_its_last_line_without_credentials`, `a_gh_that_runs_out_of_time_is_a_conflict`) |
| `TestImagesAreNotStoredWhenTheSessionIsBusy` |  | pass | `app::turns::tests::images_are_not_stored_when_the_session_is_busy` |
| `TestIsolatedSessionsGetSeparateWorktreesOutsideTheProject` |  | pass | `app::manager::isolated::tests::isolated_sessions_get_separate_worktrees_outside_the_project` (extras: `a_refused_isolated_session_leaves_nothing_behind`; `app::worktree::tests::create_worktree_checks_out_the_base_on_its_own_branch`, `create_worktree_refuses_like_go`, `session_repo_opens_a_worktree_git_made`, `gitdir_reads_relative_and_bare_paths`, `remove_worktree_without_force_keeps_unmerged_work`, `same_folder_compares_cleaned_paths`) |
| `TestIsolatedSessionsRunTurnsInParallelWithoutTouchingEachOther` |  | pass | `app::manager::isolated::tests::isolated_sessions_run_turns_in_parallel_without_touching_each_other` |
| `TestKeepClosesEverySessionOnTheLosingWorktreeAndCannotRunTwice` |  | pass | `app::manager::runs::tests::keep_closes_every_session_on_the_losing_worktree_and_cannot_run_twice` (extra: `a_failed_keep_can_be_repeated`) |
| `TestLauncherRunUIOpensBrowserWithBootstrapURL` |  | pass | `app::launcher::tests::run_ui_opens_browser_with_bootstrap_url` (extra: `run_ui_prints_the_address_when_no_browser_opens`); parity `TestUICommandMatches` |
| `TestLauncherRuntimeOwnsServerAndNonceNeverContainsAPIToken` |  | pass | `app::launcher::tests::runtime_owns_server_and_nonce_never_contains_api_token` |
| `TestLauncherServePrintsURLAndTokenAndServesAPIOnly` |  | pass | `app::launcher::tests::serve_prints_url_and_token_and_serves_api_only` (extras: `a_data_folder_in_use_is_refused`, `tests/cli.rs::serve_runs_until_interrupted`); parity `TestServeCommandMatches` |
| `TestLauncherSocketIsRandomPortAndIPv4Loopback` | `app::server::tests::socket_is_random_port_and_ipv4_loopback`; parity `TestAppServerListensOnlyOnIPv4Loopback` | pass | |
| `TestLiveDisconnectReplayRestartAndFollowupOverRealSockets` |  | pass | partly (PR 3B, the socket parts): `app::events::tests::disconnect_replay_and_restart`, `app::events::tests::replay_then_live_and_client_close_is_echoed`; parity `TestAppEventsReplayAndLiveMatch`, `TestAppEventsReplayCrossesPages`. Turns, players and the backend id in PR 3C |
| `TestLiveShutdownClosesSubscribersWithTryAgainLater` |  | pass | `app::events::tests::shutdown_closes_subscribers_with_try_again_later`, `app::hub::tests::close_drops_subscribers`; parity `TestAppEventsShutdownClosesWithTryAgainLater` (PR 3B; the running turn in PR 3C) |
| `TestLiveWebSocketBoundary` |  | pass | `app::events::tests::websocket_boundary_refusals`, `app::events::tests::websocket_boundary_accepts`, `app::events::tests::websocket_boundary_protocol_checks`, `app::events::tests::handshake_checks_match_coder_websocket`, `app::events::tests::after_is_the_first_query_value_parsed_as_go_does`, `app::events::tests::subprotocol_is_the_first_orchestra_token_as_sent`; parity `TestAppEventsHandshakeMatches` (PR 3B) |
| `TestMergeRefusesAWorktreeSwitchedToAnotherBranch` |  | pass | `app::manager::review::tests::merge_refuses_a_worktree_switched_to_another_branch` |
| `TestMergeRefusesUncommittedWorkDirtyProjectAndConflicts` |  | pass | `app::manager::review::tests::merge_refuses_uncommitted_work_dirty_project_and_conflicts` |
| `TestOnlyOneRunAtATimePerProject` |  | pass | `app::manager::runs::tests::only_one_run_at_a_time_per_project` |
| `TestOpenPRPushesBranchAndCallsGH` |  | pass | `app::manager::review::tests::open_pr_pushes_branch_and_calls_gh` |
| `TestParseRunRequestValidates` |  | pass | `app::manager::runs::request::tests::parse_run_request_validates` (extras: `each_mistake_has_gos_message`, `limits_are_in_bytes`) |
| `TestParseVerdictAndStopRule` |  | pass | `app::manager::runs::prompts::tests::parse_verdict_and_stop_rule` (extra with Go-measured results: `verdict_lines_match_like_gos_regular_expression`) |
| `TestPendingCleanupNeverReopensAClosedSession` | 2 | pass | `app::manager::tests::recovery::confirming_never_reopens_a_closed_session` (both cases; the store part: `store::tests::pending_cleanup_never_reopens_a_closed_session`) |
| `TestQuotaErrorFallsOverToTheNextAgentInTheSameWorktree` |  | pass | `app::manager::runs::tests::quota_error_falls_over_to_the_next_agent_in_the_same_worktree` (extra: `a_quota_error_without_a_fallback_fails_the_run`) |
| `TestRaceDoesNotCountAnEntrantWhoseCleanupFailed` |  | pass | `app::manager::runs::tests::race_does_not_count_an_entrant_whose_cleanup_failed` |
| `TestRaceRunsEntrantsInParallelVerifiesAndKeepsOne` |  | pass | `app::manager::runs::tests::race_runs_entrants_in_parallel_verifies_and_keeps_one` |
| `TestRealCLIPlayerCleanupDecidesWhetherTheProjectIsBlocked` |  | pass | `app::manager::tests::recovery::real_cli_player_cleanup_decides_whether_the_project_is_blocked` |
| `TestRelayFailsWhenTheReviewersCleanupFails` |  | pass | `app::manager::runs::tests::relay_fails_when_the_reviewers_cleanup_fails` |
| `TestRelayLoopsUntilTheReviewerApproves` |  | pass | `app::manager::runs::tests::relay_loops_until_the_reviewer_approves` |
| `TestRelayRefusesToStartTheReviewerAfterAgentConfigChanges` |  | pass | `app::manager::runs::tests::relay_refuses_to_start_the_reviewer_after_agent_config_changes` |
| `TestRelayStopsAfterMaxRoundsWithoutApproval` |  | pass | `app::manager::runs::tests::relay_stops_after_max_rounds_without_approval` |
| `TestReviewActionsNeedAnIdleIsolatedSession` |  | pass | `app::manager::review::tests::review_actions_need_an_idle_isolated_session` |
| `TestACommitRightAfterTheEndOfATurnWaitsForIt` |  | pass | `app::manager::review::tests::a_commit_right_after_the_end_of_a_turn_waits_for_it` |
| `TestACommitDoesNotWaitForEver` |  | pass | `app::manager::review::tests::a_commit_does_not_wait_for_ever` |
| `TestACommitDuringATurnIsRefusedAtOnce` |  | pass | `app::manager::review::tests::review_actions_need_an_idle_isolated_session` (without a time limit) |
| `TestAMessageRightAfterTheEndOfATurnWaitsForIt`, `TestAnImageRightAfterTheEndOfATurnWaitsForIt` |  | pass | `app::turns::tests::a_message_right_after_the_end_of_a_turn_waits_for_it` |
| `TestARunIgnoresTheEndOfTheTurnBeforeItsOwn` |  | pass | `app::manager::runs::tests::a_run_ignores_the_end_of_the_turn_before_its_own` |
| `TestARunCancelledWhileItWaitsStartsNothing` |  | pass | `app::manager::runs::tests::a_run_cancelled_while_it_waits_starts_nothing` |
| `TestReviewActionsNeverRunHooksTheAgentWrote` |  | pass | `app::manager::review::tests::review_actions_never_run_hooks_the_agent_wrote` |
| `TestReviewHoldsResolveALinkedDataFolder` |  | pass | `app::manager::review::tests::review_holds_resolve_a_linked_data_folder` |
| `TestReviewPromptStaysUnderThePromptLimit` |  | pass | `app::manager::runs::prompts::tests::review_prompt_stays_under_the_prompt_limit` (extra: `prompts_read_like_go`) |
| `TestReviewStateReportsBranchAheadAndDirty` |  | pass | `app::manager::review::tests::review_state_reports_branch_ahead_and_dirty` |
| `TestSamePathTreatsShortAndLongWindowsNamesAsOne` |  | skip (windows only) | `orchestra_platform::find::windows::tests::same_file_following_treats_short_and_long_names_as_one` (Windows); `find::tests::same_existing_file_compares_the_files` (all systems) |
| `TestSearchIsBoundedSafeAndCancellable` | `store::search::tests::search_is_bounded_safe_and_cancellable`, `store::search::tests::a_search_past_its_time_is_partial`, `store::search::tests::a_dropped_guard_cancels`, `app::data::tests::search_route_answers_like_go` | pass | |
| `TestSearchSessionsFindsTitlesPromptsAndAssistantText` | `store::search::tests::search_sessions_finds_titles_prompts_and_assistant_text` | pass | |
| `TestSessionCancelImmediatelyReleasesWriterAndCanRestart` |  | pass | `app::manager::tests::session_cancel_immediately_releases_writer_and_can_restart` |
| `TestSessionCancelIsBoundedWhenTheAgentNeverReturns` |  | pass | `app::manager::tests::session_cancel_is_bounded_when_the_agent_never_returns` (extra: `a_stuck_send_blocks_the_session_until_it_returns`) |
| `TestSessionCleanupFailureBlocksProjectUntilExplicitConfirmation` |  | pass | `app::manager::tests::session_cleanup_failure_blocks_project_until_explicit_confirmation` |
| `TestSessionCloseCancelsRunningTurnsAndRefusesNewOnes` |  | pass | `app::manager::tests::session_close_cancels_running_turns_and_refuses_new_ones` |
| `TestSessionCompletedPlayerIsEvictedAndReconstructedForNextTurn` |  | pass | `app::manager::tests::session_completed_player_is_evicted_and_reconstructed_for_next_turn` |
| `TestSessionConcurrentTurnsAndSameProjectSessionsAreBlocked` |  | pass | `app::manager::tests::session_concurrent_turns_and_same_project_sessions_are_blocked` |
| `TestSessionDisconnectReconnectReplaysAndTurnContinues` |  | pass | partly (PR 3B, the replay): `app::hub::tests::reconnect_replays_after_the_last_seq`, `app::hub::tests::records_published_during_replay_are_sent_once`; the turn in PR 3C |
| `TestSessionErrorWithoutTerminalEventMarksSessionError` |  | pass | `app::manager::tests::session_error_without_terminal_event_marks_session_error` |
| `TestSessionHeartbeatExceptionCancelsTurnEvenIfReportingFails` |  | pass | `app::manager::tests::session_heartbeat_exception_cancels_turn_even_if_reporting_fails` |
| `TestSessionImmediateCancelCleanupFailureIsDurableAndBlocked` |  | pass | `app::manager::tests::session_immediate_cancel_cleanup_failure_is_durable_and_blocked` |
| `TestSessionInterruptedRestartRequiresStoppedProcessConfirmation` |  | pass | `app::manager::tests::session_interrupted_restart_requires_stopped_process_confirmation` |
| `TestSessionLostLeaseStopsRunningTurn` |  | pass | `app::manager::tests::session_lost_lease_stops_running_turn` |
| `TestSessionMissingProjectIsValidationFailureBeforePlayerStarts` |  | pass | `app::manager::tests::session_missing_project_is_validation_failure_before_player_starts` |
| `TestSessionPermissionAndCancelAreSessionScoped` |  | pass | `app::manager::tests::session_permission_and_cancel_are_session_scoped` |
| `TestSessionPromptValidation` |  | pass | `app::manager::tests::session_prompt_validation` |
| `TestSessionRestartRestoresPlayerStateAndBackendID` |  | pass | `app::manager::tests::session_restart_restores_player_state_and_backend_id` |
| `TestSessionSendErrorAndPanicBecomeTurnFailures` | 2 | pass | `app::manager::tests::session_send_error_and_panic_become_turn_failures` |
| `TestSessionSlowSubscriberCannotStallTurnAndCanReplay` |  | pass | `app::hub::tests::slow_subscriber_cannot_stall_publishing_and_can_replay`, `app::hub::tests::the_queue_holds_128_records`, `app::events::tests::slow_subscriber_is_closed_and_can_replay`; parity `TestAppEventsSlowSubscriberIsClosed` (PR 3B; with a running turn in PR 3C) |
| `TestSessionSubscribeRejectsOffsetsBeyondJournal` |  | pass | `app::hub::tests::subscribe_rejects_offsets_beyond_journal` (PR 3B) |
| `TestSessionUnchangedHistoryDoesNotSnapshotEachTextDelta` |  | pass | `app::manager::tests::session_unchanged_history_does_not_snapshot_each_text_delta` |
| `TestStoreAppendDoesNotBlockOnPlantedTranscriptFIFO` |  | not run (!windows) | `store::tests::append_does_not_block_on_planted_transcript_fifo` |
| `TestStoreAppendDoesNotFollowHardlinkedTranscript` |  | pass | `store::tests::append_does_not_follow_hardlinked_transcript` |
| `TestStoreAppendDoesNotFollowPlantedTranscriptSymlink` |  | skip | `store::tests::append_does_not_follow_planted_transcript_symlink` |
| `TestStoreAppendDoesNotMirrorOutsideTranscriptFolder` |  | pass | `store::tests::append_does_not_mirror_outside_transcript_folder` |
| `TestStoreEventsStateAndReplayOffsetAreDurable` |  | pass | `store::tests::events_state_and_replay_offset_are_durable`, `store::tests::last_seq_follows_the_journal_and_survives_reopen` (PR 3B) |
| `TestStoreInvalidPathsIDsAndAgentsAreRejected` | `store::projects::tests::invalid_paths_ids_and_agents_are_rejected` | pass | |
| `TestStorePartialTranscriptMirrorIsRepairedFromJournal` |  | pass | `store::tests::partial_transcript_mirror_is_repaired_from_journal` |
| `TestStoreProjectDedupAndSessionSurviveReopen` | `store::projects::tests::project_dedup_and_session_survive_reopen` | pass | |
| `TestStoreRepairDoesNotFollowPlantedTempSymlink` |  | skip | `store::tests::repair_does_not_follow_planted_temp_symlink` |
| `TestStoreRepairReplacesSymlinkEvenWhenTargetSizeMatches` |  | skip | `store::tests::repair_replaces_symlink_even_when_target_size_matches` |
| `TestStoreRestartMarksRunningSessionInterruptedOnce` |  | pass | `store::tests::restart_marks_running_session_interrupted_once` |
| `TestStoreSecondServerOnSameDataDirIsRefused` |  | pass | `store::tests::second_server_on_same_data_dir_is_refused` |
| `TestStoreSettingsRejectUnknownKeysAndNeverAcceptSecrets` | `store::settings::tests::settings_reject_unknown_keys_and_never_accept_secrets` | pass | |
| `TestStoreStartupKeepsCompleteTranscriptFileUntouched` |  | pass | `store::tests::startup_keeps_complete_transcript_file_untouched` |
| `TestStoreStartupSkipsSessionIDThatLeavesTranscriptFolder` |  | pass | `store::tests::startup_skips_session_id_that_leaves_transcript_folder` |
| `TestStoreTerminalEventAndStatusAreAtomicAcrossRestart` |  | pass | `store::tests::terminal_event_and_status_are_atomic_across_restart` |
| `TestTranscriptSessionIDMustBeAPlainName` |  | pass | `store::tests::transcript_session_id_must_be_a_plain_name` |
| `TestUIBootstrapNoncesAreBoundedAndOldestIsEvicted` | `app::ui::tests::bootstrap_nonces_are_bounded_and_oldest_is_evicted` | pass | |
| `TestUIConcurrentNonceExchangeHasExactlyOneWinner` | `app::tests::ui_concurrent_nonce_exchange_has_exactly_one_winner` | pass | |
| `TestUIExpiredNonceAndQueryTokenCannotAuthenticate` | `app::tests::ui_expired_nonce_and_query_token_cannot_authenticate` | pass | |
| `TestUIForeignOriginAndOversizedExchangeCannotConsumeNonce` | `app::tests::ui_foreign_origin_and_oversized_exchange_cannot_consume_nonce` | pass | |
| `TestUIMissingAssetsAreRefused` | `app::tests::ui_missing_assets_are_refused`, `app::ui::tests::check_needs_index_and_assets` | pass | |
| `TestUINativePickerRequiresAPIAuth` | `app::tests::ui_native_picker_requires_api_auth` | pass | |
| `TestUINonceIsSingleUseAndRequiresExactOrigin` | `app::tests::ui_nonce_is_single_use_and_requires_exact_origin` | pass | |
| `TestUIStaticShellIsPublicButNeverContainsLaunchToken` | `app::tests::ui_static_shell_is_public_but_never_contains_launch_token`; parity `TestAppServerMatches/ui` | pass | |
| `TestUnsavedCleanupFailureStillBlocksAndCanBeConfirmed` | 2 | pass | `app::manager::tests::recovery::unsaved_cleanup_failure_still_blocks_and_can_be_confirmed` |
| `TestVerdictMustBeTheLastLineOutsideCode` |  | pass | `app::manager::runs::prompts::tests::verdict_must_be_the_last_line_outside_code` |
| `TestVerifyCleanupFailureKeepsTheWriterLock` |  | pass | `app::manager::verify::tests::verify_cleanup_failure_keeps_the_writer_lock` |
| `TestVerifyCleanupThatCannotBeSavedKeepsTheBlock` |  | pass | `app::manager::verify::tests::verify_cleanup_that_cannot_be_saved_keeps_the_block` |
| `TestVerifyRunsProjectCommandInSessionFolderAndPublishesResult` |  | pass | `app::manager::verify::tests::verify_runs_project_command_in_session_folder_and_publishes_result` (extra: `results_read_as_in_go`) |
| `TestVerifyStopsWhatItsCommandLeftRunning` |  | not run (!windows) | `app::manager::verify::tests::verify_stops_what_its_command_left_running` (Linux and macOS only, as in Go) |
| `TestVerifyThatCannotConfirmCleanupBlocksTheSession` |  | pass | `app::manager::verify::tests::verify_that_cannot_confirm_cleanup_blocks_the_session` |
| `TestCloseStopsVerify` |  | not built | `app::manager::verify::tests::close_stops_verify` |
| `TestVerifyThatCannotSaveItsCleanupRecordDoesNotRun` |  | pass | `app::manager::verify::tests::verify_that_cannot_save_its_cleanup_record_does_not_run` |
| `TestWebSocketUnauthenticatedOrCrossOriginIsRejectedBeforeAccept` | `app::tests::websocket_unauthenticated_or_cross_origin_is_rejected`, `app::security::tests::is_websocket_follows_go` | pass | over real sockets (PR 3B): `app::events::tests::websocket_boundary_refusals` |
| `TestOpenPRRefusesAnAddressChangedInASession` |  | pass | `app::manager::gitsettings::tests::open_pr_refuses_an_address_changed_in_a_session` |
| `TestAChangeInOneSessionStopsEverySessionOfTheProject` |  | pass | `app::manager::gitsettings::tests::a_change_in_one_session_stops_every_session_of_the_project` |
| `TestOpenPRSeesEverySettingThatRedirectsAPush` |  | pass | `app::manager::gitsettings::tests::open_pr_sees_every_setting_that_redirects_a_push` |
| `TestOpenPRAsksAboutAnAddressAddedAfterTheSessionStarted` |  | pass | `app::manager::gitsettings::tests::open_pr_asks_about_an_address_added_after_the_session_started` |
| `TestAnAddressCannotPassForTheOneItMentions` |  | pass | `app::manager::gitsettings::tests::an_address_cannot_pass_for_the_one_it_mentions` |
| `TestAPlainSessionCannotMakeItsAddressTheKnownOne` |  | pass | `app::manager::gitsettings::tests::a_plain_session_cannot_make_its_address_the_known_one` |
| `TestOpenPRLooksAgainBeforeThePullRequest` |  | pass | `app::manager::gitsettings::tests::open_pr_looks_again_before_the_pull_request` |
| `TestOpenPRRefusesSettingsTooLongToRead` |  | pass | `app::manager::gitsettings::tests::open_pr_refuses_settings_too_long_to_read` |
| `TestOpenPRAsksAboutSettingsThatSteerThePush` |  | pass | `app::manager::gitsettings::tests::open_pr_asks_about_settings_that_steer_the_push` |
| `TestOpenPRAsksWhenThePullRequestWouldOpenElsewhere` |  | pass | `app::manager::gitsettings::tests::open_pr_asks_when_the_pull_request_would_open_elsewhere` |
| `TestOpenPRAsksWhenOnlyTheFetchAddressChanged` |  | pass | `app::manager::gitsettings::tests::open_pr_asks_when_only_the_fetch_address_changed` |
| `TestAFirstPushNamesEverythingThatDecidesWhereItGoes` |  | pass | `app::manager::gitsettings::tests::a_first_push_names_everything_that_decides_where_it_goes` |
| `TestPullRequestTargetFollowsTheGitHubCLI` |  | pass | `app::manager::gitsettings::tests::pull_request_target_follows_the_github_cli` |
| `TestOpenPRAsksWhenNoAddressIsKnown` |  | pass | `app::manager::gitsettings::tests::open_pr_asks_when_no_address_is_known` |
| `TestThePushAddressSurvivesARestart` |  | pass | `app::manager::gitsettings::tests::the_push_address_survives_a_restart` |
| `TestCredentialsInAnAddressAreNeitherShownNorStored` |  | pass | `app::manager::gitsettings::tests::credentials_in_an_address_are_neither_shown_nor_stored` |
| `TestAPIAnswersARefusedPushWithWhatToConfirm` |  | pass | `app::review::tests::api_answers_a_refused_push_with_what_to_confirm` |
| `TestATurnThatChangesSharedGitSettingsSaysSo` |  | pass | `app::manager::gitsettings::tests::a_turn_that_changes_shared_git_settings_says_so` |
| `TestRoutineGitNotesAreNotReported` |  | pass | `app::manager::gitsettings::tests::routine_git_notes_are_not_reported` |
| `TestAChangeInAnIncludedFileIsReported` |  | pass | `app::manager::gitsettings::tests::a_change_in_an_included_file_is_reported` |
| `TestABrokenGitConfigIsReported` |  | pass | `app::manager::gitsettings::tests::a_broken_git_config_is_reported` |
| `TestAPlainSessionIsNotWatched` |  | pass | `app::manager::gitsettings::tests::a_plain_session_is_not_watched` |
| `TestAnAddressChangedAfterTheCheckGetsNoPush` |  | skip | `app::manager::gitsettings::tests::an_address_changed_after_the_check_gets_no_push` (made-up git, not on Windows) |

## `internal/bus`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestBadLinesAreSkipped` |  | pass | `core::bus::tests::bad_lines_are_skipped` |
| `TestCorruptOrMissingLockMeansUnlocked` |  | pass | `core::bus::lock::tests::corrupt_or_missing_lock_means_unlocked` |
| `TestEmitAndReadEvents` |  | pass | `core::bus::tests::emit_and_read_events` |
| `TestExpiredLockCanBeTakenAndHeartbeatExtends` |  | pass | `core::bus::lock::tests::expired_lock_can_be_taken_and_heartbeat_extends` |
| `TestLockHasOneOwnerWhenProcessesRace` |  | pass | `core::bus::lock::tests::lock_has_one_owner_when_processes_race` (helper: `race_worker`, Go's `TestMain`) |
| `TestLockRaceStress` |  | pass | `core::bus::lock::tests::lock_race_stress` |
| `TestReadFromAcceptsCRLFAndRestartsAfterTruncation` |  | pass | `core::bus::tests::read_from_accepts_crlf_and_restarts_after_truncation` |
| `TestReadFromLeavesHalfWrittenLineForNextRead` |  | pass | `core::bus::tests::read_from_leaves_half_written_line_for_next_read` |
| `TestSameAgentRefreshesLeaseAndForceOverrides` |  | pass | `core::bus::lock::tests::same_agent_refreshes_lease_and_force_overrides` |
| `TestSingleWriterRules` |  | pass | `core::bus::lock::tests::single_writer_rules` |
| `TestTryLockFileRefusesASecondHolderUntilTheFirstCloses` |  | pass | `orchestra_platform::lock::tests::daemon_lock_refuses_a_second_holder_until_the_first_closes` (extra: `daemon_lock_needs_its_folder`; across languages: parity `TestOnlyOneProgramHoldsTheDaemonLock`) |

## `internal/chat`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestACancelledTurnNeverAcceptsAPermission` |  | pass | `chat::tests::a_cancelled_turn_never_accepts_a_permission` (extra: `ctrl_c_at_a_question_denies_it`) |
| `TestAuthErrorShowsFix` |  | pass | `chat::render::tests::auth_error_shows_fix` |
| `TestColorWrapsText` |  | pass | `chat::render::tests::color_wraps_text` |
| `TestCtrlCReturnsWhenTheAgentNeverStops` |  | pass | `chat::tests::ctrl_c_returns_when_the_agent_never_stops` |
| `TestCtrlCReturnsWhenTheTerminalIsBlocked` |  | pass | `chat::tests::ctrl_c_returns_when_the_terminal_is_blocked` |
| `TestCtrlCStopsTheTurnThenExitsAtThePrompt` |  | pass | `chat::tests::ctrl_c_stops_the_turn_then_exits_at_the_prompt` (also the comparison suite's `TestChatOnATerminalMatches`, Linux only) |
| `TestFailedCleanupEndsTheConversation` |  | pass | `chat::tests::failed_cleanup_ends_the_conversation` |
| `TestFailedCleanupFailsAOneShotTurn` |  | pass | `chat::tests::failed_cleanup_fails_a_one_shot_turn` |
| `TestInteractiveApproval` |  | pass | `chat::tests::interactive_approval` |
| `TestInteractiveConversation` |  | pass | `chat::tests::interactive_conversation` |
| `TestInteractiveEOFExits` |  | pass | `chat::tests::interactive_eof_exits` |
| `TestJSONModePrintsEventsAndDeniesApprovals` |  | pass | `chat::tests::json_mode_prints_events_and_denies_approvals` |
| `TestLongOutsidePathKeepsTheFileName` |  | pass | `chat::render::tests::long_outside_path_keeps_the_file_name` |
| `TestMultiLineCommandStaysOnOneLine` |  | pass | `chat::render::tests::multi_line_command_stays_on_one_line` |
| `TestNonInteractiveApprovalDenies` |  | pass | `chat::tests::non_interactive_approval_denies` |
| `TestNotReadyAndUnknownAgent` |  | pass | `chat::tests::not_ready_and_unknown_agent` |
| `TestOneShotChat` |  | pass | `chat::tests::one_shot_chat` (also the comparison suite's `TestChatMatches`) |
| `TestOneShotCtrlCExits130` |  | pass | `chat::tests::one_shot_ctrl_c_exits_130` (also the comparison suite's `TestChatInterruptedMatches`, not on Windows) |
| `TestOneShotErrorExitsOne` |  | pass | `chat::tests::one_shot_error_exits_one` (extra: `a_failed_or_lost_send_fails_the_turn`) |
| `TestOneShotPromptFromStdin` |  | pass | `chat::tests::one_shot_prompt_from_stdin` |
| `TestRealRegistryRejectsBadPermission` |  | pass | `chat::tests::real_registry_rejects_bad_permission` |
| `TestRendersATurnWithoutColor` |  | pass | `chat::render::tests::renders_a_turn_without_color` |
| `TestTextThenToolBreaksTheLineAndUsageLine` |  | pass | `chat::render::tests::text_then_tool_breaks_the_line_and_usage_line` |
| `TestToolOutputShowsTheLastFourLines` |  | pass | `chat::render::tests::tool_output_shows_the_last_four_lines` (extra: `lines_end_like_pythons`) |
| `TestToolPathsAreRelativeToTheProject` |  | pass | `chat::render::tests::tool_paths_are_relative_to_the_project` |
| `TestToolSummaryFallbacks` |  | pass | `chat::render::tests::tool_summary_fallbacks` |

## `internal/config`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestDefaultsMatchPython` |  | pass | `core::config::tests::defaults_match_python` |
| `TestDotOrchestraConfigIsFoundLast` |  | pass | `core::config::tests::dot_orchestra_config_is_found_last` |
| `TestMalformedJSONFailsInsteadOfUsingDefaults` |  | pass | `core::config::tests::malformed_json_fails_instead_of_using_defaults` |
| `TestNoConfigFileUsesDefaultsAtRoot` |  | pass | `core::config::tests::no_config_file_uses_defaults_at_root` |
| `TestNonObjectAndWrongTypesFail` |  | pass | `core::config::tests::non_object_and_wrong_types_fail` |
| `TestOmittedKeysKeepDefaultsAndUnknownKeysAreIgnored` |  | pass | `core::config::tests::omitted_keys_keep_defaults_and_unknown_keys_are_ignored` |
| `TestSaveWritesPythonStyleJSONThatLoadsBack` |  | pass | `core::config::tests::save_writes_python_style_json_that_loads_back` |
| `TestWorkspaceRootIsResolvedAgainstTheSearchedFolder` |  | pass | `core::config::tests::workspace_root_is_resolved_against_the_searched_folder` |
| `TestYAMLConfigFailsClearly` |  | pass | `core::config::tests::yaml_config_fails_clearly` |

## `internal/daemon`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestCoordinationFileReleaseIsNeverShipped` |  | pass | `daemon::tests::coordination_file_release_is_never_shipped` (extras with Go-measured results: `detail_tests::active_writer_line_matches_gos_regexp`, `detail_tests::writer_text_is_split_like_go`, `filesystem_change_emits_progress_and_checks_the_coordination_file`) |
| `TestDirtyTreeWithoutHandoffRunsNothing` |  | pass | `daemon::tests::dirty_tree_without_handoff_runs_nothing` (extra: `detail_tests::get_status_reads_lock_and_git`, `detail_tests::status_value_has_gos_shape`) |
| `TestFailedVerificationIsNotRetriedEveryTick` |  | pass | `daemon::tests::failed_verification_is_not_retried_every_tick` |
| `TestGitNameThatGitWouldMisreadCommitsNothing` | 3 | pass | `daemon::tests::gitsync_tests::git_name_that_git_would_misread_commits_nothing` (the 3 cases in one loop; extra: `names_are_not_checked_without_auto_push`) |
| `TestFirstStartDoesNotReplayOldHandoffs` |  | pass | `daemon::tests::first_start_does_not_replay_old_handoffs` (extras: `detail_tests::cursor_file_is_read_like_go`, `detail_tests::save_cursor_writes_gos_text`) |
| `TestHandoffSentWhileDaemonDownRunsOnRestart` |  | pass | `daemon::tests::handoff_sent_while_daemon_down_runs_on_restart` (extra: `a_handled_handoff_is_not_replayed_after_restart`) |
| `TestStoppingTheDaemonStopsThePipeline` |  | not built | `daemon::tests::stopping_the_daemon_stops_the_pipeline` |
| `TestAStoppedDaemonCommitsNothing` |  | not built | `daemon::tests::stopping_the_daemon_stops_the_pipeline` (its last part) |
| `TestHandoffSkippedWhenAnotherWriterClaimedFirst` |  | pass | `daemon::tests::handoff_skipped_when_another_writer_claimed_first` |
| `TestOnErrorCommandRunsOnce` |  | pass | `daemon::tests::on_error_command_runs_once` |
| `TestPausedHandoffIsNeverCommitted` |  | pass | `daemon::tests::paused_handoff_is_never_committed` |
| `TestPostSyncCommandIsSkippedAfterASyncFailure` |  | pass | `daemon::tests::gitsync_tests::post_sync_command_is_skipped_after_a_sync_failure` (extra: `post_sync_command_runs_after_a_successful_sync`) |
| `TestRebaseConflictIsAbortedAndNothingIsPushed` |  | pass | `daemon::tests::gitsync_tests::rebase_conflict_is_aborted_and_nothing_is_pushed` |
| `TestReleasePayloadCarriesTheReleasedLock` |  | pass | `daemon::tests::release_payload_carries_the_released_lock` |
| `TestShippableHandoffRunsPipelineOnceUnderDaemonLock` |  | pass | `daemon::tests::shippable_handoff_runs_pipeline_once_under_daemon_lock` (helpers `helper_verify_lock_held` and `helper_verify_fails` play Go's `TestMain` modes; extras for `Start`, which has no Go test: `start_reports_watched_changes_until_stopped`, `start_waits_for_the_configured_debounce`, `detail_tests::debounce_converts_like_go`) |
| `TestSuccessfulHandoffPushesMainAndFastForwardsSyncBranch` |  | pass | `daemon::tests::gitsync_tests::successful_handoff_pushes_main_and_fast_forwards_sync_branch` |
| `TestWrongBranchCheckedOutCommitsNothing` |  | pass | `daemon::tests::gitsync_tests::wrong_branch_checked_out_commits_nothing` |
| `TestLogThatShrinksWhileRunningDoesNotReplayOldHandoffs` |  | pass | `daemon::tests::hardening_tests::log_that_shrinks_while_running_does_not_replay_old_handoffs` |
| `TestBadCursorStartsAtTheEndOfTheLog` | 12 | pass | `daemon::tests::hardening_tests::bad_cursor_starts_at_the_end_of_the_log` (the 12 cases in one test) |
| `TestCursorSymlinkStartsAtTheEnd` |  | skip (symlink privilege) | `daemon::tests::hardening_tests::cursor_symlink_starts_at_the_end` (skips without the symlink privilege on Windows, as Go) |
| `TestCursorThatIsNotASmallRegularFileStartsAtTheEnd` |  | pass | `daemon::tests::hardening_tests::cursor_that_is_not_a_small_regular_file_starts_at_the_end` (also exactly 64 KiB and one byte more) |
| `TestCursorTempFileDoesNotFollowADanglingSymlink` |  | skip (symlink privilege) | `daemon::tests::hardening_tests::cursor_temp_file_does_not_follow_a_dangling_symlink` (skips as Go) |
| `TestCursorTempFileDoesNotFollowASymlink` |  | skip (symlink privilege) | `daemon::tests::hardening_tests::cursor_temp_file_does_not_follow_a_symlink` (skips as Go) |
| `TestCursorTempFileDoesNotWriteThroughAHardLink` |  | pass | `daemon::tests::hardening_tests::cursor_temp_file_does_not_write_through_a_hard_link` |
| `TestDaemonBuiltWhileAnotherRanReloadsTheCursor` |  | pass | `daemon::tests::hardening_tests::daemon_built_while_another_ran_reloads_the_cursor` |
| `TestDaemonLockIsFreedWhenTheHolderDies` |  | pass | `daemon::tests::hardening_tests::daemon_lock_is_freed_when_the_holder_dies` (helper `helper_hold_daemon_lock` plays Go's `hold-daemon-lock` mode) |
| `TestGoodCursorQuirksAreKept` |  | pass | `daemon::tests::hardening_tests::good_cursor_quirks_are_kept` (extras: `detail_tests::cursor_file_is_read_like_go`, `cursor_offset_stays_within_the_log`) |
| `TestSecondDaemonOnTheSameWorkspaceIsRefused` |  | pass | `daemon::tests::hardening_tests::second_daemon_on_the_same_workspace_is_refused` (CLI text and exit code: `cli::commands::tests::start_reports_a_daemon_already_running`) |
| `TestTickDoesNotTakeTheDaemonLock` |  | pass | `daemon::tests::hardening_tests::tick_does_not_take_the_daemon_lock` |
| `TestCompleteHandoffDoesNotPublishALaterWritersWork` |  | pass | `daemon::tests::handoff_tests::complete_handoff_does_not_publish_a_later_writers_work` |
| `TestLaterWritersHandoffIsSkippedAsTreeChanged` |  | pass | `daemon::tests::handoff_tests::complete_handoff_does_not_publish_a_later_writers_work` |
| `TestEditWithoutAClaimAfterACompleteHandoffIsNotPublished` |  | pass | `daemon::tests::handoff_tests::edit_without_a_claim_after_a_complete_handoff_is_not_published` |
| `TestCommitAfterACompleteHandoffIsNotPublished` |  | pass | `daemon::tests::handoff_tests::commit_after_a_complete_handoff_is_not_published` |
| `TestTreeChangedDuringVerificationIsNotPublished` |  | pass | `daemon::tests::handoff_tests::tree_changed_during_verification_is_not_published` |
| `TestChangeDuringVerificationNamesTheFiles` |  | pass | `daemon::tests::handoff_tests::tree_changed_during_verification_is_not_published` |
| `TestHandoffWithoutASnapshotIsNotPublishedInAGitWorkspace` |  | pass | `daemon::tests::handoff_tests::handoff_without_a_snapshot_is_not_published_in_a_git_workspace` |
| `TestReleaseRecordsTheHandedOffTree` |  | pass | `daemon::tests::handoff_tests::release_records_the_handed_off_tree` |
| `TestReleaseOutsideAGitWorkspaceRecordsNoSnapshot` |  | pass | `daemon::tests::handoff_tests::release_outside_a_git_workspace_records_no_snapshot` |
| `TestHandoffShipsWhenTheRuntimeFolderIsNotIgnored` |  | pass | `daemon::tests::handoff_tests::handoff_ships_when_the_runtime_folder_is_not_ignored` |
| `TestCommitHookThatAddsFilesIsUndone` |  | pass | `daemon::tests::handoff_tests::commit_hook_that_adds_files_is_undone` |
| `TestReleaseReportsAMissingSnapshot` |  | pass | `daemon::tests::handoff_tests::release_reports_a_missing_snapshot` |
| `TestCommitMadeDuringTheFetchIsNotPublished` |  | pass | `daemon::tests::publish_tests::commit_made_during_the_fetch_is_not_published` |
| `TestCommitMadeBetweenThePushesIsNotPublished` |  | pass | `daemon::tests::publish_tests::commit_made_between_the_pushes_is_not_published` |
| `TestCommitMadeJustBeforeTheDaemonsIsNotPublished` |  | pass | `daemon::tests::publish_tests::commit_made_just_before_the_daemons_is_not_published` |
| `TestCommitMadeJustAfterTheDaemonsIsNotPublished` |  | pass | `daemon::tests::publish_tests::commit_made_just_after_the_daemons_is_not_published` |
| `TestHandoffIsRebasedOntoTheRemotesNewCommits` |  | pass | `daemon::tests::publish_tests::handoff_is_rebased_onto_the_remotes_new_commits` |
| `TestCommitMadeDuringTheRebaseIsNeitherPublishedNorLost` |  | pass | `daemon::tests::publish_tests::commit_made_during_the_rebase_is_neither_published_nor_lost` |
| `TestCommitsMadeBeforeTheReleaseArePublished` |  | pass | `daemon::tests::publish_tests::commits_made_before_the_release_are_published` |
| `TestUncommittedWorkStopsThePushWithoutAutoCommit` |  | pass | `daemon::tests::publish_tests::uncommitted_work_stops_the_push_without_auto_commit` |
| `TestHandoffShipsFromASubfolderOfTheRepository` |  | pass | `daemon::tests::publish_tests::handoff_ships_from_a_subfolder_of_the_repository` |
| `TestHandedOffFilesCommittedBySomeoneElseAreNotReportedAsPublished` |  | pass | `daemon::tests::publish_tests::handed_off_files_committed_by_someone_else_are_not_reported_as_published` |
| `TestCommitMadeWhileTheFilesAreUpdatedIsKept` |  | pass | `daemon::tests::publish_tests::commit_made_while_the_files_are_updated_is_kept` |
| `TestAnAmendedCommitIsNotUndone` |  | pass | `daemon::tests::publish_tests::an_amended_commit_is_not_undone` |
| `TestSyncFailureHidesCredentials` |  | pass | `daemon::tests::publish_tests::sync_failure_hides_credentials` |
| `TestHandoffIsNotPublishedToAnAddressChangedWhileTheDaemonRuns` |  | pass | `daemon::tests::remote_tests::handoff_is_not_published_to_an_address_changed_while_the_daemon_runs` |
| `TestHandoffIsNotRebasedOntoAnAddressChangedWhileTheDaemonRuns` |  | pass | `daemon::tests::remote_tests::handoff_is_not_rebased_onto_an_address_changed_while_the_daemon_runs` |
| `TestAnAddressChangedDuringTheCommitIsCaughtBeforeThePush` |  | pass | `daemon::tests::remote_tests::an_address_changed_during_the_commit_is_caught_before_the_push` |
| `TestAnAddressChangedAfterTheFirstPushStopsTheSyncBranches` |  | pass | `daemon::tests::remote_tests::an_address_changed_after_the_first_push_stops_the_sync_branches` |
| `TestRestartingTheDaemonAcceptsTheNewAddress` |  | pass | `daemon::tests::remote_tests::restarting_the_daemon_accepts_the_new_address` |
| `TestAChangedAddressDoesNotMatterWithoutPushing` |  | pass | `daemon::tests::remote_tests::a_changed_address_does_not_matter_without_pushing` |
| `TestAnAddressChangedAfterTheLastCheckGetsNothing` |  | skip | `daemon::tests::remote_tests::an_address_changed_after_the_last_check_gets_nothing` (made-up git, not on Windows) |
| `TestCommitsFromAChangedAddressAreNotTaken` |  | pass | `daemon::tests::remote_tests::commits_from_a_changed_address_are_not_taken`; the second case is `commits_from_an_address_changed_just_before_the_fetch_are_not_taken` (made-up git, not on Windows) |
| `TestABranchFetchedFromAChangedAddressIsNotRebasedOnto` |  | pass | `daemon::tests::remote_tests::a_branch_fetched_from_a_changed_address_is_not_rebased_onto` |
| `TestARemoteThatComesAndGoesIsNotTrusted` |  | skip | `daemon::tests::remote_tests::a_remote_that_comes_and_goes_is_not_trusted` (made-up git, not on Windows) |

## `internal/gitsync`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestParsePorcelainZKeepsFirstCharacterAndHandlesRenames` |  | pass | `gitsync::tests::parse_porcelain_z_keeps_first_character_and_handles_renames` |
| `TestStatusAgainstARealRepository` |  | pass | `gitsync::tests::status_against_a_real_repository` |
| `TestGitStepsRefuseNamesThatGitWouldReadAsOptions` |  | pass | `gitsync::tests::git_steps_refuse_names_that_git_would_read_as_options` (fake git on `PATH` in a child test process) |
| `TestGitStepsStillRunWithNormalNames` |  | pass | `gitsync::tests::git_steps_still_run_with_normal_names` (same) |
| `TestNameErrorTexts` |  | pass | `gitsync::tests::name_error_texts` |
| `TestSnapshotLeavesTheIndexAsItIs` |  | pass | `gitsync::snapshot::tests::snapshot_leaves_the_index_as_it_is` |
| `TestSnapshotBeforeTheFirstCommit` |  | pass | `gitsync::snapshot::tests::snapshot_before_the_first_commit` |
| `TestRuntimeFolderIsLeftOutOfSnapshotAndStaging` |  | pass | `gitsync::snapshot::tests::runtime_folder_is_left_out_of_snapshot_and_staging` |
| `TestTrackedFileInTheRuntimeFolderIsStaged` |  | pass | `gitsync::snapshot::tests::tracked_file_in_the_runtime_folder_is_staged` |
| `TestRuntimeFolderIsLeftOutBeforeTheFirstCommit` |  | pass | `gitsync::snapshot::tests::runtime_folder_is_left_out_before_the_first_commit` |
| `TestUndoCommitLeavesABranchThatMoved` |  | pass | `gitsync::snapshot::tests::undo_commit_leaves_a_branch_that_moved` |
| `TestAnAddressIsShownWithItsServerOrNotAtAll` |  | pass | `gitsync::address::tests::an_address_is_shown_with_its_server_or_not_at_all` |
| `TestShownSpellsOutWhatMisleads` |  | pass | `gitsync::address::tests::shown_spells_out_what_misleads` |
| `TestHideCredentialsInMessages` |  | pass | `gitsync::address::tests::hide_credentials_in_messages` |
| `TestCleanNameHidesCredentials` |  | pass | `gitsync::address::tests::clean_name_hides_credentials` |
| `TestRouteChangesAndKey` |  | pass | `gitsync::route::tests::route_changes_and_key` |
| `TestRouteKnowsWherePullRequestsOpen` |  | pass | `gitsync::route::tests::route_knows_where_pull_requests_open` |
| `TestReadRouteTellsAMissingRemoteFromAFailure` |  | pass | `gitsync::route::tests::read_route_tells_a_missing_remote_from_a_failure` |
| `TestReadRouteSeesWhatSteersAPush` |  | pass | `gitsync::route::tests::read_route_sees_what_steers_a_push` |
| `TestSnapshotSeesAnEditMadeRightAfterStaging` |  | pass | `gitsync::snapshot::tests::snapshot_sees_an_edit_made_right_after_staging` |
| `TestCopyWaitsForAnIndexThatGitIsReplacing` |  | pass | `gitsync::snapshot::tests::snapshot_reads_an_index_that_git_is_replacing` (Windows only; Rust needs one try) |
| `TestAFetchGoesWhereTheRouteLed` |  | pass | `gitsync::pin::tests::a_fetch_goes_where_the_route_led` (the 5 cases in one loop) |
| `TestAPinKeepsSettingsFromTheEnvironment` |  | pass | `gitsync::pin::tests::a_pin_keeps_settings_from_the_environment` (in a child process) |
| `TestAFetchByNameWithoutAPin` |  | pass | `gitsync::pin::tests::a_fetch_by_name_without_a_pin` |
| `TestAPushGoesNowhereElse` |  | pass | `gitsync::pin::tests::a_push_goes_nowhere_else` (the 5 cases in one loop) |
| `TestAGuardedPushIsTheUsualPush` |  | pass | `gitsync::pin::tests::a_guarded_push_is_the_usual_push` |
| `TestAGuardedPushWorksWithGitLFS` |  | pass | `gitsync::pin::tests::a_guarded_push_works_with_git_lfs` (skipped without git-lfs, as in Go) |
| `TestTheGuardDoesNotFollowTheProjectsHook` |  | pass | `gitsync::pin::tests::the_guard_does_not_follow_the_projects_hook` |
| `TestAPushRunsTheProgramThatWasChecked` |  | pass | `gitsync::pin::tests::a_push_runs_the_program_that_was_checked` |
| `TestAPushGuardNeedsACheckedAddress` |  | pass | `gitsync::pin::tests::a_push_guard_needs_a_checked_address` (extra: `a_route_does_not_show_the_addresses_git_has`) |

## `internal/model`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestEventIDsAndRandomHex` |  | pass | `core::model::tests::event_ids_and_random_hex` |
| `TestHandoffFromDictDefaults` |  | pass | `core::model::tests::handoff_from_dict_defaults` |
| `TestNowIsUnixSecondsWithAFraction` |  | pass | `core::model::tests::now_is_unix_seconds_with_a_fraction` |
| `TestParseEventDefaultsAndErrors` | 17 | pass | `core::model::tests::parse_event_defaults_and_errors` (all 17 cases) |
| `TestParseEventTypeKeepsOnlyKnownTypes` |  | pass | `core::model::tests::parse_event_type_keeps_only_known_types` |
| `TestPyFloatAndLockExpiry` |  | pass | `core::model::tests::py_float_and_lock_expiry` |
| `TestPyStrFormatsLikePython` |  | pass | `core::model::tests::py_str_formats_like_python` |
| `TestStateValuesAreTheOnDiskStrings` |  | pass | `core::model::tests::state_values_are_the_on_disk_strings` |

## `internal/openrouter`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestApprovedCommandStreamsOutput` |  | pass | `openrouter::player::tests::approved_command_streams_output` |
| `TestAskModeWritePausesUntilApproved` |  | pass | `openrouter::player::tests::ask_mode_write_pauses_until_approved` |
| `TestBadToolAndEscapeAreToolFailuresNotTurnCrashes` |  | pass | `openrouter::player::tests::bad_tool_and_escape_are_tool_failures_not_turn_crashes` |
| `TestCancelDuringCommandKillsItAndRecordsCancellation` |  | pass | `openrouter::player::tests::cancel_during_command_kills_it_and_records_cancellation` |
| `TestCancelDuringModelCatalog` |  | pass | `openrouter::client::tests::cancel_during_model_catalog`, and over a real socket `openrouter::https::tests::cancel_during_model_catalog` |
| `TestCancelDuringRetryBackoffPreventsSecondRequest` |  | pass | `openrouter::client::tests::cancel_during_retry_backoff_prevents_second_request`, and over a real socket `openrouter::https::tests::cancel_during_retry_backoff_prevents_second_request` |
| `TestCancelPendingPermissionPreservesValidFollowupHistory` |  | pass | `openrouter::player::tests::cancel_pending_permission_preserves_valid_followup_history` |
| `TestCatalogFiltersToolsAndStreamPostsContract` |  | pass | `openrouter::client::tests::catalog_filters_tools_and_stream_posts_contract`, and over a real socket `openrouter::https::tests::catalog_filters_tools_and_stream_posts_contract` |
| `TestCatalogIsCachedAcrossNewClients` |  | pass | `openrouter::client::tests::catalog_is_cached_across_new_clients` |
| `TestCatalogOutputLimitIsUsedInsteadOf2048` |  | pass | `openrouter::player::tests::catalog_output_limit_is_used_instead_of_2048` |
| `TestClientReadsKeyFromKeyringLazily` |  | pass | `openrouter::client::tests::client_reads_key_lazily` (a fake key source; extras: `request_debug_hides_the_key`, `debug_output_hides_secrets`) |
| `TestConcurrentRequestIsRefused` |  | pass | `openrouter::client::tests::concurrent_request_is_refused` |
| `TestConcurrentSendIsRefused` |  | pass | `openrouter::player::tests::concurrent_send_is_refused` |
| `TestContextEstimateUsesReportedPromptTokens` |  | pass | `openrouter::player::tests::context_estimate_uses_reported_prompt_tokens` |
| `TestContextIncludesProjectInstructions` |  | pass | `openrouter::player::tests::context_includes_project_instructions` |
| `TestCredentialsUseKeyringNames` |  | pass | `orchestra_platform::keys::tests::keys_are_validated_and_errors_hide_the_reason` (the names, the checks and the errors; `cli::key::tests::save_key_interactive` for the command; the real keyring under test names in the key test tool) |
| `TestDecodeBlobFallsBackToUTF8` |  | pass (windows only) | `orchestra_platform::keys::windows::tests::decode_blob_falls_back_to_utf8` (Windows) |
| `TestDeniedCommandReturnsResultToModelWithoutExecution` |  | pass | `openrouter::player::tests::denied_command_returns_result_to_model_without_execution` |
| `TestExternalCancelStopsConsumptionDuringIdleRead` |  | pass | `openrouter::client::tests::external_cancel_stops_consumption_during_idle_read`, and over a real socket `openrouter::https::tests::external_cancel_stops_consumption_during_idle_read` |
| `TestFailedCommandCleanupEndsTheTurnAndIsReported` |  | pass | `openrouter::player::tests::failed_command_cleanup_ends_the_turn_and_is_reported` |
| `TestFragmentedCallsEditThenFollowupWithUsage` |  | pass | `openrouter::player::tests::fragmented_calls_edit_then_followup_with_usage` |
| `TestHTTPErrorExplainsReasonAndRedactsActualKey` |  | pass | `openrouter::client::tests::http_error_explains_reason_and_redacts_actual_key`, and over a real socket `openrouter::https::tests::http_error_explains_reason_and_redacts_actual_key` |
| `TestHiddenPromptRefusesNonTerminal` |  | pass | `tests/cli.rs::openrouter_key_refuses_a_stdin_that_is_no_terminal` (extras: `orchestra_platform::terminal::tests::a_line_is_edited_like_go`; the comparison suite's `TestKeyWithoutATerminalIsRefused`, and `TestKeyPromptMatches` on a real terminal, Linux only) |
| `TestIdleReadTimeoutFailsTheStream` |  | pass | `openrouter::client::tests::idle_read_timeout_fails_the_stream`, and over a real socket `openrouter::https::tests::idle_read_timeout_fails_the_stream` |
| `TestImagesStayReferencesInHistoryAndBecomeDataURLsInRequests` |  | pass | `openrouter::images::tests::images_stay_references_in_history_and_become_data_urls_in_requests` |
| `TestLargeInstructionFilesFitFresh32kContext` |  | pass | `openrouter::player::tests::large_instruction_files_fit_fresh_32k_context` |
| `TestLengthRecoveryDiscardsPartialToolsThenAcceptsSmallerWrite` |  | pass | `openrouter::player::tests::length_recovery_discards_partial_tools_then_accepts_smaller_write` |
| `TestMalformedNestedStreamBecomesNormalizedError` |  | pass | `openrouter::player::tests::malformed_nested_stream_becomes_normalized_error` |
| `TestMalformedToolArgumentsAreToolFailures` |  | pass | `openrouter::player::tests::malformed_tool_arguments_are_tool_failures` |
| `TestMissingKeyFailsBeforeNetwork` |  | pass | `openrouter::client::tests::missing_key_fails_before_network` |
| `TestMissingModelInCatalogIsTurnError` |  | pass | `openrouter::player::tests::missing_model_in_catalog_is_turn_error` |
| `TestMissingOrDuplicateCallIdentityIsRejected` |  | pass | `openrouter::player::tests::missing_or_duplicate_call_identity_is_rejected` |
| `TestOldTurnsSummarizedWithoutBreakingToolGroups` |  | pass | `openrouter::player::tests::old_turns_summarized_without_breaking_tool_groups` |
| `TestOnlyStoredAttachmentsAreEverRead` |  | pass | `openrouter::images::tests::only_stored_attachments_are_ever_read` |
| `TestOnlyTheLatestImagesAreSentAgain` |  | pass | `openrouter::images::tests::only_the_latest_images_are_sent_again` |
| `TestPermissionAnsweredFromAnotherGoroutine` |  | pass | `openrouter::player::tests::permission_answered_from_another_thread` |
| `TestPersistedSnapshotRestoresHistoryUsageWithoutCredentials` |  | pass | `openrouter::player::tests::persisted_snapshot_restores_history_usage_without_credentials` |
| `TestPromptMeasurementSurvivesPlayerEvictionAndRestore` |  | pass | `openrouter::player::tests::prompt_measurement_survives_player_eviction_and_restore` |
| `TestPyDumpsMatchesPythonJSON` |  | pass | `openrouter::json::tests::py_dumps_matches_python_json` |
| `TestReasoningDetailsAreMergedIntoHistory` |  | pass | `openrouter::player::tests::reasoning_details_are_merged_into_history` |
| `TestRedactAndRetryAfter` |  | pass | `openrouter::client::tests::redact_hides_the_key_and_bearer_credentials`, `openrouter::retry_after::tests::retry_after_matches_go` (18 headers measured with Go; hexadecimal differs, pending PORTING row) |
| `TestRedirectIsRefused` |  | pass | `openrouter::client::tests::redirect_is_refused`, and over a real socket `openrouter::https::tests::redirect_is_refused` |
| `TestRestoreRejectsInvalidState` |  | pass | `openrouter::player::tests::restore_rejects_invalid_state` |
| `TestRestoreRepairsUnansweredToolsWithoutReexecuting` |  | pass | `openrouter::player::tests::restore_repairs_unanswered_tools_without_reexecuting` |
| `TestResumeIsExplicitlyUnsupportedUntilSessionStorage` |  | pass | `openrouter::player::tests::resume_is_explicitly_unsupported_until_session_storage` |
| `TestRetriesTransientHTTPOnlyBeforeAnyStreamedChunk` |  | pass | `openrouter::client::tests::retries_transient_http_only_before_any_streamed_chunk`, and over a real socket `openrouter::https::tests::retries_transient_http_only_before_any_streamed_chunk` |
| `TestSSECommentsMultilineUsageAndDone` |  | pass | `openrouter::client::tests::sse_comments_multiline_usage_and_done` |
| `TestSSEMidstreamErrorIsNotSuccess` |  | pass | `openrouter::client::tests::sse_midstream_error_is_not_success` |
| `TestSSETruncatedOrInvalidStreamIsError` |  | pass | `openrouter::client::tests::sse_truncated_or_invalid_stream_is_error` |
| `TestSaveKeyInteractive` |  | pass | `cli::key::tests::save_key_interactive` (extra: `a_key_that_cannot_be_saved_is_exit_2`) |
| `TestHiddenPromptReadsOneLine` |  | not built | the comparison suite's `TestKeyPromptMatches` (`a key`) (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_what_is_typed` |
| `TestCtrlDEndsTheLine` |  | not built | the comparison suite's `TestKeyPromptMatches` (`Ctrl+D after a key`) (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_what_is_typed` |
| `TestCtrlZCancelsTheHiddenPrompt` |  | not built | the comparison suite's `TestKeyPromptMatches` (`Ctrl+Z after a key`) (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_what_is_typed` |
| `TestASignalCancelsTheHiddenPrompt` |  | not built | the comparison suite's `TestKeyPromptMatches` (`Ctrl+C`, `terminated`, `hung up`, `Ctrl+\`, `stopped`) (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_what_is_typed` |
| `TestAStoppedHiddenPromptIsCancelledWhenItGoesOn` |  | not built | the comparison suite's `TestKeyPromptMatches` (`going on after a stop`) (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_what_is_typed` |
| `TestTheRestOfAPasteIsDropped` |  | not built | the comparison suite's `TestKeyPromptMatches` (`only the first line`) (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_what_is_typed` |
| `TestWhatWasTypedBeforeThePromptIsDropped` |  | not built | the comparison suite's `TestKeyPromptMatches` (`typed before the prompt`) (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_what_is_typed` |
| `TestAReaderThatIsGoneLeavesTheEchoOn` |  | not built | the comparison suite's `TestKeyPromptIntoAPipeMatches` (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_a_reader_that_is_gone_leaves_the_echo_on` |
| `TestAHangupDoesNotSaveAPartOfTheKey` |  | not built | the comparison suite's `TestKeyPromptThatHangsUpSavesNothing` (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_a_hangup_does_not_save_a_part_of_the_key` |
| `TestAKeyPastedAgainWhileSavingIsDropped` |  | not built | the comparison suite's `TestKeyPastedAgainWhileSavingIsDropped` (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_a_key_pasted_again_while_saving_is_dropped` |
| `TestAPasteWithCtrlCSavesNothing` |  | not built | the comparison suite's `TestKeyTypedAfterCtrlCIsNotSaved` (both programs on a real terminal, Linux only); without Go: `tests/program/test_program.py`, `TypingTheKey.test_a_paste_with_ctrl_c_saves_nothing` |
| `TestSecurityAddLineQuotesEachField` |  | pass | `keys::keychain_text::tests::the_save_command_quotes_like_go` |
| `TestSecurityAddLineRefusesLineBreaksAndNUL` |  | pass | `keys::keychain_text::tests::the_save_command_refuses_line_breaks_and_nul` |
| `TestStepLimitFinishesWithError` |  | pass | `openrouter::player::tests::step_limit_finishes_with_error` |
| `TestStreamFailureDoesNotExecutePartialToolCall` |  | pass | `openrouter::player::tests::stream_failure_does_not_execute_partial_tool_call` |
| `TestSummariesNeverCarryLocalImagePaths` |  | pass | `openrouter::images::tests::summaries_never_carry_local_image_paths` |
| `TestSummaryAlsoRespectsSmallModelOutputCeiling` |  | pass | `openrouter::player::tests::summary_also_respects_small_model_output_ceiling` |
| `TestWindowsVaultReadsPythonCompoundTargetAndKeepsOtherUser` |  | pass (windows only) | `orchestra_platform::keys::windows::tests::reads_compound_target_and_keeps_other_user` (Windows) |
| `TestWindowsVaultUsesPythonKeyringLayout` |  | pass (windows only) | `orchestra_platform::keys::windows::tests::uses_python_keyring_layout` (Windows) |

## `internal/players`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestAntigravityCancelledEnvelope` |  | pass | `players::mappers_tests::antigravity_cancelled_envelope` |
| `TestAntigravityCommandAndEditTurn` |  | pass | `players::mappers_tests::antigravity_command_and_edit_turn` |
| `TestAntigravityDeniedCommandIsExplainedNotSilent` |  | pass | `players::mappers_tests::antigravity_denied_command_is_explained_not_silent` |
| `TestAntigravityErrorEnvelope` |  | pass | `players::mappers_tests::antigravity_error_envelope` |
| `TestAntigravityReplyKeepsTheDoneTail` |  | pass | `players::mappers_tests::antigravity_reply_keeps_the_done_tail` |
| `TestAntigravityWriteFileReportsAChangedFile` |  | pass | `players::mappers_tests::antigravity_write_file_reports_a_changed_file` |
| `TestAwaitSendOnlyLimitsACancelledSend` |  | pass | `players::tests::await_send_only_limits_a_cancelled_send` |
| `TestBadPermissionRejected` |  | pass | `players::mappers_tests::bad_permission_rejected` |
| `TestCLIIsStoppedWhenItsOutputCannotBeRead` |  | pass | `players::cliplayer::tests::cli_is_stopped_when_its_output_cannot_be_read` |
| `TestCLIPlayerCleanupSucceedsForRealProcesses` |  | pass | `players::cliplayer::tests::cleanup_succeeds_for_real_processes` (the missing CLI half: `missing_command_completes_with_error` |
| `TestCLIPlayerShowsAJobObjectRefusalWithoutFailingCleanup` |  | pass | `players::cliplayer::tests::shows_a_job_object_refusal_without_failing_cleanup` |
| `TestCLIPlayerReportsFailedCleanupHoweverTheTurnEnds` | 4 | pass | `players::cliplayer::tests::reports_failed_cleanup_however_the_turn_ends` |
| `TestClaudeAndAntigravityPermissions` |  | pass | `players::mappers_tests::claude_and_antigravity_permissions` |
| `TestClaudeEditToolReportsChangedFile` |  | pass | `players::mappers_tests::claude_edit_tool_reports_changed_file` |
| `TestClaudeErrorResult` |  | pass | `players::mappers_tests::claude_error_result` |
| `TestClaudeSendsImagesAsOneStreamJSONMessage` |  | pass | `players::tests::claude_sends_images_as_one_stream_json_message` |
| `TestClaudeToolTurn` |  | pass | `players::mappers_tests::claude_tool_turn` |
| `TestClaudeWriteThatCreatesAFileIsAnAdd` |  | pass | `players::mappers_tests::claude_write_that_creates_a_file_is_an_add` |
| `TestCodexAppApprovalIdsDifferBetweenTurns` |  | pass | `players::codexapp::tests::approval_ids_differ_between_turns` |
| `TestCodexAppAsksBeforeACommandAndRunsItWhenAllowed` |  | pass | `players::codexapp::tests::asks_before_a_command_and_runs_it_when_allowed` |
| `TestCodexAppCancelEndsTheTurnEvenIfCodexStopsReading` |  | pass | `players::codexapp::tests::cancel_ends_the_turn_even_if_codex_stops_reading` |
| `TestCodexAppCancelInterruptsTheTurn` |  | pass | `players::codexapp::tests::cancel_interrupts_the_turn` |
| `TestCodexAppDeclinedChangeAndFileEvents` |  | pass | `players::codexapp::tests::declined_change_and_file_events` |
| `TestCodexAppDeclinesWriteAccessOutsideTheProject` |  | pass | `players::codexapp::tests::declines_write_access_outside_the_project` |
| `TestCodexAppFailedTurnAndEarlyExitBecomeErrors` |  | pass | `players::codexapp::tests::failed_turn_and_early_exit_become_errors` |
| `TestCodexAppRefusesToRunWhenCodexIgnoresThePermissions` |  | pass | `players::codexapp::tests::refuses_to_run_when_codex_ignores_the_permissions` |
| `TestCodexAppRefusesUnsupportedServerRequests` |  | pass | `players::codexapp::tests::refuses_unsupported_server_requests` |
| `TestCodexAppReportsFailedCleanup` |  | pass | `players::codexapp::tests::reports_failed_cleanup` |
| `TestCodexAppResumesTheThreadInReadOnlyMode` |  | pass | `players::codexapp::tests::resumes_the_thread_in_read_only_mode` |
| `TestCodexAppSendsImagesAsLocalImageInput` |  | pass | `players::codexapp::tests::sends_images_as_local_image_input` |
| `TestCodexEditTurn` |  | pass | `players::mappers_tests::codex_edit_turn` |
| `TestCodexErrorTurnReportsOnceAndKeepsWarningAsNotice` |  | pass | `players::mappers_tests::codex_error_turn_reports_once_and_keeps_warning_as_notice` |
| `TestCodexNewAndResumeCommands` |  | pass | `players::mappers_tests::codex_new_and_resume_commands` |
| `TestCodexResumeTurn` |  | pass | `players::mappers_tests::codex_resume_turn` |
| `TestDisplayCommandUnwrapsShells` |  | pass | `players::mappers_tests::display_command_unwraps_shells`; also parity `TestPlayersDisplayCommandMatches` (30005 generated command lines, Go regex vs Rust) |
| `TestPlayerCancelKillsTheWholeTree` |  | pass | `players::cliplayer::tests::cancel_kills_the_whole_tree` |
| `TestPlayerCrashWithoutTurnEndStillCompletes` |  | pass | `players::cliplayer::tests::crash_without_turn_end_still_completes` |
| `TestPlayerFullTurnAndSessionID` |  | pass | `players::cliplayer::tests::full_turn_and_session_id` |
| `TestPlayerMissingCommandCompletesWithError` |  | pass | `players::cliplayer::tests::missing_command_completes_with_error` |
| `TestPlayerStdinRoundTripWithShellCharacters` |  | pass | `players::cliplayer::tests::stdin_round_trip_with_shell_characters` |
| `TestSessionIDsThatReachArgvMustBePlain` |  | pass | `players::tests::session_ids_that_reach_argv_must_be_plain` |
| `TestWhichPlayersAcceptImages` |  | pass | `players::tests::which_players_accept_images` |

## `internal/policy`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestCompleteAfterLeaseExpiredDoesNotShip` |  | pass | `core::policy::tests::complete_after_lease_expired_does_not_ship` |
| `TestCompleteFromAnotherAgentDoesNotShip` |  | pass | `core::policy::tests::complete_from_another_agent_does_not_ship` |
| `TestCompleteFromTheLockHolderShips` |  | pass | `core::policy::tests::complete_from_the_lock_holder_ships` |
| `TestCompleteWithoutAHeldLockDoesNotShip` |  | pass | `core::policy::tests::complete_without_a_held_lock_does_not_ship` |
| `TestFailedNeverShips` |  | pass | `core::policy::tests::failed_never_ships` |
| `TestLockMissingExpiryDoesNotShip` |  | pass | `core::policy::tests::lock_missing_expiry_does_not_ship` |
| `TestPausedNeverShips` |  | pass | `core::policy::tests::paused_never_ships` |
| `TestUnknownStatusNeverShips` |  | pass | `core::policy::tests::unknown_status_never_ships` |

## `internal/proctree`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestConfirmGivesUpAndKeepsTheCause` |  | pass | `proctree::confirm_gives_up_and_keeps_the_cause` |
| `TestConfirmRetriesUntilTheTreeIsGone` |  | pass | `proctree::confirm_retries_until_the_tree_is_gone` |
| `TestKillGroupConfirmsAStoppedGroup` |  | not run (!windows) | `proctree::unix::kill_group_confirms_a_stopped_group` |
| `TestKillGroupNeedsAGoneGroupNotJustASentSignal` |  | not run (!windows) | `proctree::unix::kill_group_needs_a_gone_group_not_just_a_sent_signal` |
| `TestKillGroupRefusesUnsafeGroups` |  | not run (!windows) | `proctree::unix::kill_group_refuses_unsafe_groups` |
| `TestKillJobCountsAndStopsALiveProcess` |  | pass (windows only) | `proctree::windows::kill_job_counts_and_stops_a_live_process` |
| `TestTheCountOfProcessesIsRightAtEveryStackDepth` |  | pass (windows only) | not needed (owner, 2026-12-26), as Rust hands Windows real pointers, which the compiler keeps valid during the call, never an address as a number |
| `TestANewJobEndsItsProcessesWhenItIsClosed` |  | pass (windows only) | `orchestra_platform::proctree::windows::tests::dropping_a_job_ends_its_processes` |
| `TestKillJobNeedsAUsableJob` |  | pass (windows only) | not needed: a Rust `Job` always owns an open handle (PORTING.md) |
| `TestKillJobNeedsAnEmptyJobNotJustASuccessfulKill` |  | pass (windows only) | `proctree::windows::kill_job_needs_an_empty_job_not_just_a_successful_kill` |
| `TestOnlyZombiesTellsDeadFromRunning` |  | not run (linux) | `proctree::linux::only_zombies_tells_dead_from_running` |
| `TestParseStatHandlesOddCommandNames` |  | not run (linux) | `proctree::linux::parse_stat_handles_odd_command_names` |
| `TestReapIsBoundedAndIgnoresTheExitError` |  | pass | `proctree::reap_is_bounded_and_ignores_the_exit_error` |

## `internal/pyjson`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestAstralCharacterBecomesSurrogatePair` |  | pass | `core::pyjson::tests::astral_character_becomes_surrogate_pair` |
| `TestEscapedQuotesInsideStringsAreLeftAlone` |  | pass | `core::pyjson::tests::escaped_quotes_inside_strings_are_left_alone` |
| `TestMarshalIndentKeepsColonSpaceAndEscapes` |  | pass | `core::pyjson::tests::marshal_indent_keeps_colon_space_and_escapes` |
| `TestMarshalMatchesPythonDumps` |  | pass | `core::pyjson::tests::marshal_matches_python_dumps` |

## `internal/registry`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestCheckHealthOverride` |  | pass | `players::registry::tests::check_health_override` |
| `TestCheckNotInstalled` |  | pass | `players::registry::tests::check_not_installed` |
| `TestCheckWithFakeCLI` |  | pass | `players::registry::tests::check_with_fake_cli` (the fake is named by its full path instead of being put on `PATH`); parity `TestPlayersTurns` |
| `TestGetUnknown` |  | pass | `players::registry::tests::get_unknown` |
| `TestLoggedInParsesClaudeJSON` |  | pass | `players::registry::tests::logged_in_parses_claude_json` |
| `TestPlayersInPythonOrder` |  | pass | `players::registry::tests::players_in_python_order` |
| `TestReady` |  | pass | `players::registry::tests::ready` |
| `TestVersionLineIgnoresTheCleanupNote` |  | pass | `players::registry::tests::version_line_ignores_the_cleanup_note` |

## `internal/runner`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestArgsCommandExitCodeAndStderr` |  | pass | `runner::run::tests::args_command_exit_code_and_stderr` |
| `TestKillAfterNormalExitEndsLeftoverProcesses` |  | pass | `runner::stream::tests::kill_after_normal_exit_ends_leftover_processes` (and `process::confirming_after_a_normal_exit_ends_what_was_left_running`) |
| `TestKillConfirmsANormalStopAndALeftover` |  | pass | `runner::stream::tests::kill_confirms_a_normal_stop_and_a_leftover` |
| `TestKillReturnsWhenTheProcessCannotBeStopped` |  | pass | `runner::stream::tests::kill_returns_when_the_process_cannot_be_stopped` |
| `TestKillThatPanicsIsNeverClean` |  | pass | `runner::stream::tests::kill_that_panics_is_never_clean` |
| `TestParsedJSONTakesLastObjectLine` |  | pass | `runner::run::tests::parsed_json_takes_last_object_line` |
| `TestPayloadKeepsTheLast64KB` |  | pass | `runner::run::tests::payload_keeps_the_last_64kb` |
| `TestRunEndsWhatTheCommandLeftRunning` |  | pass | `runner::run::tests::run_ends_what_the_command_left_running` |
| `TestRunFindsShimOnPathAndRefusesUnsafeArgument` |  | pass (windows only) | `runner::run::shimguard_tests::run_finds_shim_on_path_and_refuses_unsafe_argument` (`PATH` set in a child test process) |
| `TestRunGuardSeesCmdShimsWithTrailingSpacesOrDots` |  | pass (windows only) | `runner::run::shimguard_tests::run_guard_sees_cmd_shims_with_trailing_spaces_or_dots` |
| `TestRunPassesMetacharactersToNonShimPrograms` |  | pass | `runner::run::shimguard_tests::run_passes_metacharacters_to_non_shim_programs` |
| `TestRunPassesPlainArgumentsToShims` |  | pass (windows only) | `runner::run::shimguard_tests::run_passes_plain_arguments_to_shims` |
| `TestRunRefusesCmdMetacharactersInShimArguments` |  | pass (windows only) | `runner::run::shimguard_tests::run_refuses_cmd_metacharacters_in_shim_arguments` (the secret goes in `Options::env`, not the test's own environment) |
| `TestRunRefusesShimWhosePathHasCmdMetacharacters` |  | pass (windows only) | `runner::run::shimguard_tests::run_refuses_shim_whose_path_has_cmd_metacharacters` and `runner::run::shimguard_tests::run_refuses_shim_on_path_whose_path_has_cmd_metacharacters` (its `PATH` part, in a child test process), with `find::cmd_files_whose_path_cmd_exe_would_read_are_refused` and `find::shim_commands_check_the_path_the_name_and_the_arguments` |
| `TestRunScriptRefusesUnsafeArgumentToBatchScript` |  | pass (windows only) | `runner::run::shimguard_tests::run_script_refuses_unsafe_argument_to_batch_script` |
| `TestRunScriptUsesPythonForPyFiles` |  | pass | `runner::run::tests::run_script_uses_python_for_py_files` |
| `TestRunWithoutAJobObjectStillRunsButIsNeverClean` |  | pass (windows only) | `process::windows::a_command_without_a_job_runs_but_is_never_confirmed` (`Runner::run` starts every command through the same `process::spawn(cmd, false)`) |
| `TestShellStringCommand` |  | pass | `runner::run::tests::shell_string_command` |
| `TestShellStringWithSeveralQuotedParts` |  | pass | `runner::run::tests::shell_string_with_several_quoted_parts` |
| `TestStartFailureIsAResultNotAPanic` |  | pass | `runner::run::tests::start_failure_is_a_result_not_a_panic` |
| `TestStdinIsReleasedWhenTheProcessCannotBeStopped` |  | pass | `runner::stream::tests::stdin_is_released_when_the_process_cannot_be_stopped` |
| `TestStreamGuardSeesCmdShimsWithTrailingSpacesOrDots` |  | pass (windows only) | `runner::stream::tests::stream_guard_sees_cmd_shims_with_trailing_spaces_or_dots` (and `find::cmd_files_named_with_trailing_spaces_or_dots_refuse_arguments`) |
| `TestStreamInteractiveStdinCarriesAConversation` |  | pass | `runner::stream::tests::stream_interactive_stdin_carries_a_conversation` |
| `TestStreamKillEndsTheWholeTree` |  | pass | `runner::stream::tests::stream_kill_ends_the_whole_tree` (and `process::killing_a_group_ends_the_whole_tree`) |
| `TestStreamMissingCommand` |  | pass | `runner::stream::tests::stream_missing_command` |
| `TestStreamReadsLinesAndStdin` |  | pass | `runner::stream::tests::stream_reads_lines_and_stdin` |
| `TestStreamRefusesUnsafeArgumentsToCmdShims` |  | pass | `runner::stream::tests::stream_refuses_unsafe_arguments_to_cmd_shims` (and `find::cmd_files_refuse_arguments_cmd_exe_would_read`) |
| `TestStreamRefusesToStartWithoutAJobObject` |  | pass (windows only) | `process::windows::a_command_that_needs_a_job_never_runs_without_one` and `process::windows::spawn_ends_a_command_that_could_not_join_its_job` (`start_stream` starts through `process::spawn(cmd, true)`; the job refusal can only be injected there) |
| `TestTimeoutKillsGrandchildrenOfAShellCommand` |  | pass | `runner::run::tests::timeout_kills_grandchildren_of_a_shell_command` |
| `TestTimeoutResult` |  | pass | `runner::run::tests::timeout_result` |
| `TestACancelledCommandIsStopped` |  | not built | `runner::run::tests::a_cancelled_command_is_stopped` |
| `TestUnconfirmedCleanupIsNeverASuccess` | 4 | pass | `runner::run::tests::unconfirmed_cleanup_is_never_a_success` (all 4 cases) |
| `TestWaitIsLimitedOnlyAfterTheCommandWasStopped` |  | pass | `runner::run::tests::wait_is_limited_only_after_the_command_was_stopped` |

## `internal/tools`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestAmbiguousEditChangesNothing` |  | pass || `tools::fs::tests::ambiguous_edit_changes_nothing` |
| `TestBadArgumentsAndLargeReadsAreBounded` |  | pass || `tools::fs::tests::bad_arguments_and_large_reads_are_bounded` |
| `TestBinaryAndOversizeFilesAreRefused` |  | pass || `tools::fs::tests::binary_and_oversize_files_are_refused` |
| `TestCancelDoesNotDeadlockWhileOutputIsStreaming` |  | pass || `tools::shell::tests::cancel_does_not_deadlock_while_output_is_streaming` |
| `TestCleanupSucceedsAfterOrdinaryCommands` |  | pass || `tools::shell::tests::cleanup_succeeds_after_ordinary_commands` |
| `TestCommandRunsInProjectAndCapsOutput` |  | pass || `tools::shell::tests::command_runs_in_project_and_caps_output` |
| `TestCommandTimeoutOverrideIsBounded` |  | pass || `tools::shell::tests::command_timeout_override_is_bounded` |
| `TestDanglingJunctionsCannotRedirectWritesOutside` |  | pass || `tools::fs::tests::dangling_junctions_cannot_redirect_writes_outside` (Windows) |
| `TestDanglingSymlinkCannotWriteOutside` |  | skip || `tools::fs::tests::dangling_symlink_cannot_write_outside` (skips without symlink privilege, like Go) |
| `TestEveryStopProblemCountsAsFailedCleanup` | 2 | pass || `tools::shell::tests::every_stop_problem_counts_as_failed_cleanup` (both cases) |
| `TestFailedCleanupIsKeptWhenOutputHandlingPanics` |  | pass || `tools::shell::tests::failed_cleanup_is_kept_when_output_handling_panics` |
| `TestFailedCleanupIsReportedHoweverTheCommandEnds` | 3 | pass || `tools::shell::tests::failed_cleanup_is_reported_however_the_command_ends` (all 3 cases) |
| `TestFnmatchSets` |  | pass || `tools::text::tests::fnmatch_sets` (extra: `fnmatch_matches_python`, `translate_matches_gos_text`) |
| `TestGlobStarIsOneSegmentAndDoubleStarIncludesRoot` |  | pass || `tools::fs::tests::glob_star_is_one_segment_and_double_star_includes_root` |
| `TestHardlinkAliasCannotModifyProtectedMetadata` |  | pass || `tools::fs::tests::hardlink_alias_cannot_modify_protected_metadata` |
| `TestJunctionEscapeIsRefusedWithoutSymlinkPrivileges` |  | pass || `tools::fs::tests::junction_escape_is_refused_without_symlink_privileges` (Windows; extra: `junction_inside_the_project_is_followed_but_not_walked`, `resolve_sees_a_swapped_junction`) |
| `TestMaximalSubpartReplacement` |  | pass || `tools::shell::decode::tests::maximal_subpart_replacement` (extra: `invalid_bytes_are_replaced_like_go`) |
| `TestNonZeroExitIsFailure` |  | pass || `tools::shell::tests::non_zero_exit_is_failure` |
| `TestOutputStreamsBeforeCommandFinishesAndCancelKills` |  | pass || `tools::shell::tests::output_streams_before_command_finishes_and_cancel_kills` (extra: `cancel_kills_descendants`) |
| `TestPolicyModesGateWritesAndCommands` |  | pass || `tools::tests::policy_modes_gate_writes_and_commands` |
| `TestReadFileLineRanges` |  | pass || `tools::fs::tests::read_file_line_ranges` (extra: `read_file_ranges_at_the_edges`) |
| `TestSchemasAreFreshAndComplete` |  | pass || `tools::tests::schemas_are_fresh_and_complete`; exact text: `TestToolPolicyAndSchemasMatch` |
| `TestSearchCapIsVisibleEvenWithoutMatches` |  | pass || `tools::fs::tests::search_cap_is_visible_even_without_matches` |
| `TestSecretLookingVariablesAreHidden` |  | pass || `tools::shell::env::tests::secret_looking_variables_are_hidden` |
| `TestShellEnvironmentExcludesSecretSuffixes` |  | pass || `tools::shell::env::tests::the_command_environment_leaves_out_secrets`; with a real command: `tools::shell::tests::a_real_command_never_sees_the_users_keys` |
| `TestSplitLinesMatchesPython` |  | pass || `tools::text::tests::split_lines_matches_python` |
| `TestStopReturnsWhenTheCommandCannotBeStopped` |  | pass || `tools::shell::tests::stop_returns_when_the_command_cannot_be_stopped` |
| `TestSymlinkEscapeIsNotReadOrSearched` |  | skip || `tools::fs::tests::symlink_escape_is_not_read_or_searched` (skips without symlink privilege, like Go; extra: `symlink_inside_the_project_is_followed`) |
| `TestTimeoutKillsDescendantAfterParentHasExited` |  | pass || `tools::shell::tests::timeout_kills_descendant_after_parent_has_exited` |
| `TestTimeoutReturnsFailure` |  | pass || `tools::shell::tests::timeout_returns_failure` |
| `TestTraversalAndAbsoluteEscapeAreRejected` |  | pass || `tools::fs::tests::traversal_and_absolute_escape_are_rejected` (extra: `empty_and_nul_paths_are_refused`) |
| `TestUnicodeOutputIsUTF8` |  | pass || `tools::shell::tests::unicode_output_is_utf8` (Windows) |
| `TestWindowsDevicesAndStreamPathsAreRefused` |  | pass || `tools::fs::tests::windows_devices_and_stream_paths_are_refused` (extra: `windows_aliases_of_a_file_resolve_to_it`, `windows_short_names_resolve_to_long_names`, `system_errors_use_gos_text`) |
| `TestWriteReadEditAndFind` |  | pass || `tools::fs::tests::write_read_edit_and_find` |
| `TestWriteReportsAddThenUpdate` |  | pass || `tools::fs::tests::write_reports_add_then_update` |
| `TestWritesCannotModifyGitOrOrchestraMetadata` |  | pass || `tools::fs::tests::writes_cannot_modify_git_or_orchestra_metadata` |

## `internal/watcher`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestReportsChangedFilesAfterDebounceAndSkipsIgnored` |  | pass | `watcher::tests::reports_changed_files_after_debounce_and_skips_ignored` (extras with Go-measured results: `paths_come_sorted_by_bytes_in_one_call`, `every_change_restarts_the_debounce`, `removed_and_renamed_files_are_reported`, `nothing_under_a_skipped_folder_is_reported`, `a_single_watched_file_ignores_its_neighbors`, `a_permission_change_is_not_reported` (Linux), `an_attribute_change_is_reported_on_windows_unlike_go` (Windows, approved PORTING row), `a_file_under_a_recursive_root_adds_no_second_watch`, `a_root_and_a_file_below_it_both_work`, `chmod_like_events_are_dropped`, `a_panicking_callback_does_not_stop_the_watcher`, `stop_drops_changes_still_waiting`, `a_missing_watch_path_is_skipped`, `paths_stay_under_a_root_reached_through_a_link` (Linux, macOS), `new_makes_paths_absolute_and_clean`, `rel_matches_gos_filepath_rel`) |
| `TestShouldIgnoreMatchesPythonRules` |  | pass | `watcher::tests::should_ignore_matches_python_rules` (extras: `should_ignore_lowercases_like_go_on_windows` (Windows), `should_ignore_keeps_case_off_windows` (Linux, macOS), `watcher::fnmatch::tests::lowercase_matches_gos_tolower_for_every_character`) |
| `TestTranslateCharacterClasses` |  | pass | `watcher::fnmatch::tests::translate_character_classes` (extras: `translate_builds_gos_expression_text`, `patterns_go_cannot_compile_are_errors_with_gos_text`, `matching_follows_gos_regexp`, `repetitions_follow_gos_rules`, `watcher::tests::new_refuses_a_pattern_go_cannot_compile`) |

## `internal/webui`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestBuiltUIIsEmbeddedWithEveryAssetItLoads` |  | pass | `app::ui::tests::the_built_in_page_has_every_file_it_loads` |

## `tools/release`

| Go test | Cases | On Windows | Rust test |
|---|---:|---|---|
| `TestArtifactNames` |  | pass | Go's release tool is gone. `package.sh` names the packages, and CI builds and starts all six |
| `TestChecksumFileListsEveryArtifact` |  | pass | Go's release tool is gone. `packages.yml` runs `sha256sum` on exactly six files |
| `TestVersionsMustBeTags` |  | pass | Go's release tool is gone. `package.sh` checks the version with one pattern; no test of its own |

## Skipped on Windows

- `internal/tools`: `TestSymlinkEscapeIsNotReadOrSearched`
- `internal/tools`: `TestDanglingSymlinkCannotWriteOutside`
- `internal/app`: `TestSamePathTreatsShortAndLongWindowsNamesAsOne`
- `internal/app`: `TestStoreAppendDoesNotFollowPlantedTranscriptSymlink`
- `internal/app`: `TestStoreRepairDoesNotFollowPlantedTempSymlink`
- `internal/app`: `TestStoreRepairReplacesSymlinkEvenWhenTargetSizeMatches`

## Found missing in this list on 2026-12-28

Every Go test was looked up again before the Go code was removed. These four had a Rust test, but no
line here:

| Go test | Rust test |
|---|---|
| `TestAgentConfigChangesAreFoundWhereTheDiffHidesThem` | `agent_config_changes_are_found_where_the_diff_hides_them` |
| `TestIgnoredFilesWithoutAgentConfigPassTheGuard` | `ignored_files_without_agent_config_pass_the_guard` |
| `TestGuardWalkRefusesPathsItCannotFind` | `the_guard_walk_refuses_paths_it_cannot_find` |
| `TestAgentConfigInAFolderWithAnUndecodableNameIsRefused` | `agent_config_in_a_folder_with_an_undecodable_name_is_refused` |

These checks were only in the comparison suite and have a Rust test of their own since then:

| Comparison suite | Rust |
|---|---|
| `TestOnlyOneProgramWinsTheWriterLock` | `tests/cli.rs`, `only_one_program_wins_the_writer_lock` |
| `TestParallelEventsAreNeverMixedUpOrLost` | `tests/cli.rs`, `events_written_at_once_are_never_mixed_up_or_lost` |
| `TestALockIsFreedWhenItsHolderCrashes` | `tests/cli.rs`, `a_killed_server_frees_its_data_folder` |
| `TestToolPolicyAndSchemasMatch` | `tools::tests::schemas_are_sent_word_for_word`, with Go's text |
| `TestNodeBehindAShimGetsTheArgumentsSent` | `runner::shimguard_tests`, `the_program_behind_a_shim_gets_the_arguments_sent` (Windows) |
| `TestSavedKeysMatch` | `keys::keyring_tests`, with the real keyring in CI |
| `TestSignalsStopWhatIsRunning`, the hidden key prompt, chat on a terminal | `tests/program/test_program.py` (Linux) |
| `TestBuiltUIIsEmbeddedWithEveryAssetItLoads` (Go's own test) | `app::ui::tests::the_built_in_page_has_every_file_it_loads` |

Not carried over: comparing whole answers and files with Go's word for word, in hundreds of made-up
situations. The last run had no unapproved difference; from now on, Rust's own tests say what is right.
