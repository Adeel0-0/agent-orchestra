import type { ReactNode } from "react";
import {
  AudioLines,
  ChevronDown,
  FolderOpen,
  RefreshCw,
  Search,
  Settings as SettingsIcon,
} from "lucide-react";
import type { Need } from "./attention";
import { shortcut } from "./composer";
import { useNewLook } from "./look";
import { NeedsList } from "./Needs";
import { RowMenu } from "./RowMenu";
import type { Project } from "./types";

/** A command at the top of the sidebar, with its keys. */
function Command({
  name,
  keys,
  here = false,
  run,
}: {
  name: string;
  keys: string;
  /** Its page is open. */
  here?: boolean;
  run: () => void;
}) {
  return (
    <button
      className={`rail-command ${here ? "here" : ""}`}
      aria-current={here ? "page" : undefined}
      onClick={run}
    >
      {name}
      <kbd aria-hidden="true">{shortcut(keys).replace("+", " ")}</kbd>
    </button>
  );
}

/** A project with its menu. In the old look it is only the project. */
function ProjectRow({
  project,
  noRemoval,
  remove,
  children,
}: {
  project: Project;
  noRemoval: () => string;
  remove: () => void;
  children: ReactNode;
}) {
  if (!useNewLook()) return children;
  return (
    <RowMenu
      label={project.name}
      actions={[
        {
          name: "Remove from the list",
          about:
            "The folder and its sessions stay. Open the folder again to get them back.",
          not: noRemoval(),
          act: remove,
        },
      ]}
    >
      {children}
    </RowMenu>
  );
}

/** The sidebar: commands, what needs the user, and the projects with their sessions. */
export function Rail({
  projects,
  projectId,
  opening,
  needs,
  inUse,
  agents,
  known,
  checking,
  onNewSession,
  projectName,
  agentName,
  onPointer,
  onFocus,
  openFolder,
  openProject,
  openNeed,
  newSession,
  findProject,
  refreshAgents,
  openSettings,
  noRemoval,
  removeProject,
  children,
}: {
  projects: readonly Project[];
  projectId: string | null;
  /** A folder is being opened. */
  opening: boolean;
  needs: readonly Need[];
  inUse: boolean;
  /** How many agents are ready, and whether that is being checked again. */
  agents: number;
  /** Of how many, once the first check is done. */
  known: number;
  checking: boolean;
  /** The page of a new session is open. */
  onNewSession: boolean;
  projectName: (id: string) => string;
  agentName: (id: string) => string;
  onPointer: (inside: boolean) => void;
  onFocus: (inside: boolean) => void;
  openFolder: () => void;
  openProject: (id: string) => void;
  openNeed: (need: Need) => void;
  newSession: () => void;
  findProject: () => void;
  refreshAgents: () => void;
  openSettings: () => void;
  /** Why a project can't leave the list now; empty when it can. */
  noRemoval: (id: string) => string;
  removeProject: (project: Project) => void;
  /** The sessions of the open project. */
  children: ReactNode;
}) {
  const isNew = useNewLook();
  return (
    <aside
      className="sidebar"
      aria-label="Projects and sessions"
      onPointerEnter={() => onPointer(true)}
      onPointerLeave={() => onPointer(false)}
      onFocus={(event) => {
        if (event.target.matches(":focus-visible")) onFocus(true);
      }}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) onFocus(false);
      }}
    >
      <div className="brand">
        <span className="brand-mark">
          <AudioLines size={21} />
        </span>
        <strong>Orchestra</strong>
        <span className="local-label">Local</span>
      </div>
      {isNew && projectId && (
        <>
          <Command
            name="New session"
            keys="N"
            here={onNewSession}
            run={newSession}
          />
          <Command name="Search" keys="K" run={findProject} />
        </>
      )}
      <button
        className="button open-folder"
        onClick={openFolder}
        disabled={opening}
      >
        <FolderOpen size={16} />
        Open folder
        <kbd aria-hidden="true">
          {isNew ? shortcut("O").replace("+", " ") : shortcut("O")}
        </kbd>
      </button>
      <NeedsList
        needs={needs}
        held={inUse}
        projectName={projectName}
        agentName={agentName}
        open={openNeed}
      />
      <div className="rail-title">
        <h2>Projects</h2>
        {!isNew && (
          <button
            className="icon-button"
            aria-label="Find project"
            title={`Find project (${shortcut("K")})`}
            onClick={findProject}
          >
            <Search size={14} />
          </button>
        )}
      </div>
      <nav className="project-list">
        {projects.length === 0 ? (
          <p className="rail-empty">Your projects stay on this machine.</p>
        ) : (
          projects.map((item) => (
            <div className="project-group" key={item.id}>
              <ProjectRow
                project={item}
                noRemoval={() => noRemoval(item.id)}
                remove={() => removeProject(item)}
              >
                <button
                  className={`project-item ${item.id === projectId ? "selected" : ""}`}
                  onClick={() => openProject(item.id)}
                  title={item.path}
                >
                  <FolderOpen size={15} />
                  <span>{item.name}</span>
                  <ChevronDown size={13} />
                </button>
              </ProjectRow>
              {isNew && item.id === projectId && (
                <p className="project-path">{item.path}</p>
              )}
              {item.id === projectId && children}
            </div>
          ))
        )}
      </nav>
      <div className="rail-bottom">
        {isNew ? (
          // Who is ready, and what the others need, is in the settings.
          <button className="settings-link" onClick={openSettings}>
            {known
              ? `${agents} of ${known} agents ready`
              : checking
                ? "Checking agents…"
                : "Agents not checked"}
          </button>
        ) : (
          <div className="agent-summary">
            <span className={`status-dot ${agents ? "ready" : "unknown"}`} />
            {checking
              ? "Checking agents…"
              : `${agents} agent${agents === 1 ? "" : "s"} ready`}
            <button
              className="icon-button"
              aria-label="Refresh agents"
              onClick={refreshAgents}
            >
              <RefreshCw size={13} />
            </button>
          </div>
        )}
        <button
          className="settings-link"
          aria-label="Settings"
          onClick={openSettings}
        >
          <SettingsIcon size={16} />
          Settings<span>{shortcut(",")}</span>
        </button>
      </div>
    </aside>
  );
}
