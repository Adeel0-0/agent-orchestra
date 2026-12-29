import { useEffect, useState, type RefObject } from "react";
import { ACCESS_LEVELS, accessName, accessText } from "./access";
import { AGENTS, agentName, agentRow } from "./agents";
import type { Api } from "./api";
import { Menu, MenuChoice, MenuList } from "./Menu";
import {
  effortFor,
  effortName,
  findModels,
  lacksDefault,
  levelsOf,
  modelLabel,
  modelOf,
  type OfferedModel,
} from "./offers";
import type { Health } from "./types";
import { useOffer } from "./useOffer";

/** From this many on, the list has a field to search in. */
const MANY = 12,
  /** So many are drawn at once. */
  DRAWN = 80;

export function AgentMenu({
  label = "Agent",
  value,
  health,
  button,
  disabled,
  note,
  change,
}: {
  label?: string;
  value: string;
  health: readonly Health[];
  button?: RefObject<HTMLElement | null>;
  disabled?: boolean;
  /** What choosing another one means here. */
  note?: string;
  change: (player: string) => void;
}) {
  return (
    <Menu
      label={label}
      text={agentName(value)}
      strong
      button={button}
      disabled={disabled}
    >
      {(close) => (
        <>
          <MenuList label={label}>
            {AGENTS.map(({ id, name }) => {
              const found = health.find((item) => item.id === id),
                row = found && agentRow(found);
              return (
                <MenuChoice
                  key={id}
                  name={name}
                  end={row?.word}
                  chosen={id === value}
                  choose={() => {
                    close();
                    if (id !== value) change(id);
                  }}
                />
              );
            })}
          </MenuList>
          {note && <p className="menu-note">{note}</p>}
        </>
      )}
    </Menu>
  );
}

export type ModelChoice = { model: string; effort: string | null };

/** The model and how long it thinks. Both belong together: not every model has every level. */
export function ModelMenu({
  api,
  label = "Model",
  player,
  value,
  disabled,
  note,
  change,
}: {
  api: Api;
  label?: string;
  player: string;
  value: ModelChoice;
  disabled?: boolean;
  note?: string;
  change: (choice: ModelChoice) => void;
}) {
  const { offer, loading, ask } = useOffer(api, player),
    [query, setQuery] = useState(""),
    [typing, setTyping] = useState(false);
  // Asked before the menu is opened, so that it has its entries then.
  useEffect(() => ask(), [ask]);
  const { model, effort } = value;
  const choose = (next: string) =>
    change({
      model: next,
      // A level that the other model doesn't have would be refused.
      effort: effortFor(offer, next, effort),
    });
  const levels = levelsOf(offer, model),
    many = (offer?.models.length ?? 0) > MANY || player === "openrouter",
    found = findModels(offer, query),
    main = found.filter((item) => !item.more),
    typed = query.trim(),
    known = offer?.models.some((item) => item.id === typed);
  const unlisted = model !== "" && offer !== null && !modelOf(offer, model);
  return (
    <Menu
      label={label}
      text={
        player === "openrouter" && !model
          ? "Choose a model"
          : modelLabel(offer, model, effort)
      }
      disabled={disabled}
      opened={() => {
        setQuery("");
        setTyping(false);
        ask();
      }}
    >
      {(close) => {
        const entry = (item: OfferedModel) => {
          const id = item.default ? "" : item.id;
          return (
            <MenuChoice
              key={item.id}
              name={item.name}
              about={item.about}
              chosen={id === model}
              choose={() => {
                close();
                choose(id);
              }}
            />
          );
        };
        return (
          <>
            {(many || typing) && (
              <input
                className="menu-field"
                aria-label="Find or name a model"
                placeholder={many ? "Find a model" : "Name of the model"}
                value={query}
                autoComplete="off"
                spellCheck={false}
                ref={(field) => {
                  if (typing) field?.focus();
                }}
                onChange={(event) => setQuery(event.target.value)}
              />
            )}
            <MenuList label={label}>
              {lacksDefault(offer, player) && !typed && (
                <MenuChoice
                  name="Default model"
                  about="The agent decides"
                  chosen={!model}
                  choose={() => {
                    close();
                    choose("");
                  }}
                />
              )}
              {unlisted && !typed && (
                <MenuChoice
                  name={modelLabel(offer, model, null)}
                  about="Not in the agent’s own list"
                  chosen
                  choose={close}
                />
              )}
              {main.slice(0, DRAWN).map(entry)}
              {found.some((item) => item.more) && (
                <div role="group" aria-label="More models">
                  <p className="menu-heading" aria-hidden="true">
                    More models
                  </p>
                  {found.filter((item) => item.more).map(entry)}
                </div>
              )}
              {typed && !known && (
                <MenuChoice
                  name={`Use “${typed}”`}
                  about="The agent refuses a name it doesn’t know"
                  chosen={false}
                  choose={() => {
                    close();
                    choose(typed);
                  }}
                />
              )}
              {!many && !typing && offer !== null && (
                <button
                  type="button"
                  role="menuitem"
                  className="menu-choice quiet"
                  tabIndex={-1}
                  onClick={() => setTyping(true)}
                >
                  <span className="menu-name">Another model…</span>
                </button>
              )}
              {levels.length > 0 && !typed && (
                <div className="menu-levels" role="group" aria-label="Thinking">
                  <p className="menu-heading" aria-hidden="true">
                    Thinking
                  </p>
                  <div>
                    {levels.map((level) => (
                      <button
                        key={level ?? ""}
                        type="button"
                        role="menuitemradio"
                        aria-checked={level === effort}
                        tabIndex={-1}
                        onClick={() => {
                          close();
                          change({ model, effort: level });
                        }}
                      >
                        {level === null ? "Default" : effortName(level)}
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </MenuList>
            {main.length > DRAWN && (
              <p className="menu-note">
                {main.length - DRAWN} more. Type to find one.
              </p>
            )}
            {loading && !offer?.models.length && (
              <p className="menu-note" role="status">
                Asking {agentName(player)} for its models…
              </p>
            )}
            {!loading && offer?.error && (
              <p className="menu-note" role="alert">
                {agentName(player)} didn’t tell its models. {offer.error}{" "}
                <button
                  type="button"
                  className="link-button"
                  onClick={(event) => {
                    // The button goes away while it asks: the keys stay in the menu.
                    event.currentTarget.closest<HTMLElement>(".menu")?.focus();
                    ask(true);
                  }}
                >
                  Try again
                </button>
              </p>
            )}
            {note && <p className="menu-note">{note}</p>}
          </>
        );
      }}
    </Menu>
  );
}

export function AccessMenu({
  label = "Access",
  player,
  value,
  note,
  change,
}: {
  label?: string;
  player: string;
  value: string;
  note?: string;
  change: (level: string) => void;
}) {
  return (
    <Menu label={label} text={accessName(value)}>
      {(close) => (
        <>
          <MenuList label={label}>
            {ACCESS_LEVELS.map((level) => (
              <MenuChoice
                key={level}
                name={accessName(level)}
                about={accessText(player, level)}
                chosen={level === value}
                choose={() => {
                  close();
                  if (level !== value) change(level);
                }}
              />
            ))}
          </MenuList>
          {note && <p className="menu-note">{note}</p>}
        </>
      )}
    </Menu>
  );
}
