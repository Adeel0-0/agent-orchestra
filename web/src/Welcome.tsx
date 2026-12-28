import {
  ArrowUpRight,
  AudioLines,
  Check,
  FolderOpen,
  ShieldCheck,
} from "lucide-react";
import { AgentTable } from "./AgentTable";
import { agentName } from "./agents";
import { shortcut } from "./composer";
import { useNewLook } from "./look";
import type { Health } from "./types";

type Props = {
  health: readonly Health[];
  /** The agents are being looked at. */
  checking: boolean;
  check: () => void;
  openFolder: () => void;
  /** A folder is being chosen or opened. */
  opening: boolean;
  /** The folder is chosen in a window of the system. */
  native: boolean;
};

/** The first run: no project yet. */
export const Welcome = (props: Props) =>
  useNewLook() ? <FirstRun {...props} /> : <OldWelcome {...props} />;

function FirstRun({
  health,
  checking,
  check,
  openFolder,
  opening,
  native,
}: Props) {
  const none = health.length > 0 && !health.some((item) => item.ready);
  return (
    <section className="welcome">
      <div className="first-run">
        <h1>Open a project to start</h1>
        <p className="first-lead">
          Choose the folder that holds your code. Agents work there, on this
          computer.
        </p>
        <div className="first-open">
          <button
            className="button primary"
            onClick={openFolder}
            disabled={opening}
          >
            Open folder
            <kbd aria-hidden="true">{shortcut("O").replace("+", " ")}</kbd>
          </button>
          {opening && native && (
            <span role="status">
              Choose it in the folder window. It may be behind this one.
            </span>
          )}
        </div>
        <AgentTable health={health} checking={checking} check={check} />
        <p className="first-note">
          {none ? (
            <strong>
              No agent is ready yet. Run the command beside one of them in a
              terminal, then check again.{" "}
            </strong>
          ) : (
            "One agent is enough to start. "
          )}
          Orchestra keeps its history on this computer. Your prompts, and the
          code an agent reads, are sent to that agent’s provider.
        </p>
      </div>
    </section>
  );
}

function OldWelcome({ health, checking, openFolder, opening }: Props) {
  return (
    <section className="welcome">
      <div className="welcome-content">
        <div className="welcome-symbol">
          <AudioLines size={36} />
        </div>
        <h1>Open a project to start</h1>
        <p>
          A place for your code, your agents,
          <br />
          and the next thing you want to build.
        </p>
        <button
          className="button primary"
          onClick={openFolder}
          disabled={opening}
        >
          <FolderOpen size={17} />
          Open folder
        </button>
        <div className="agent-health">
          <div className="section-heading">
            <h2>Your agents</h2>
            <span>
              {checking ? "Checking availability…" : "On this machine"}
            </span>
          </div>
          {health.map((item) => (
            <div className="health-row" key={item.id}>
              <span className={`agent-avatar ${item.id}`}>
                {agentName(item.id)[0]}
              </span>
              <div>
                <strong>{agentName(item.id)}</strong>
                <span>
                  {item.ready
                    ? "Ready to work"
                    : item.path
                      ? "Sign in or configure access"
                      : "Not set up"}
                </span>
                {!item.ready && item.fix && <code>{item.fix}</code>}
              </div>
              {item.ready ? <Check size={16} /> : <ArrowUpRight size={15} />}
            </div>
          ))}
        </div>
        <p className="welcome-footer">
          <ShieldCheck size={13} />
          Your projects and conversations stay on your machine.
        </p>
      </div>
    </section>
  );
}
