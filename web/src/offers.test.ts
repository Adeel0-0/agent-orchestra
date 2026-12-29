import { describe, expect, it } from "vitest";
import {
  effortName,
  effortsOf,
  findModels,
  modelLabel,
  modelOf,
  readOffer,
  type Offer,
} from "./offers";

const claude: Offer = readOffer({
  models: [
    {
      id: "default",
      name: "Default (recommended)",
      about: "Opus 5.6 · For complex work",
      default: true,
      more: false,
      efforts: ["low", "high"],
      default_effort: null,
    },
    {
      id: "sonnet",
      name: "Sonnet 5.6",
      about: "Most efficient",
      default: false,
      more: false,
      efforts: ["low", "medium", "high"],
      default_effort: "medium",
    },
    {
      id: "claude-opus-5-5",
      name: "Opus 5.5",
      about: "",
      default: false,
      more: true,
      efforts: [],
      default_effort: null,
    },
  ],
  error: null,
});

describe("what an agent offers", () => {
  it("knows the model by its id, and the default when none is chosen", () => {
    expect(modelOf(claude, "sonnet")?.name).toBe("Sonnet 5.6");
    expect(modelOf(claude, "")?.id).toBe("default");
    expect(modelOf(claude, "something typed")).toBeUndefined();
    expect(modelOf(null, "")).toBeUndefined();
  });
  it("names the choice in a few words, and says what the default is", () => {
    expect(modelLabel(claude, "sonnet", "high")).toBe("Sonnet 5.6, high");
    expect(modelLabel(claude, "sonnet", null)).toBe("Sonnet 5.6");
    // "Default" says nothing; the agent tells which one it is.
    expect(modelLabel(claude, "", null)).toBe("Opus 5.6");
    expect(modelLabel(claude, "", "high")).toBe("Opus 5.6, high");
    // Not loaded yet, or a model the agent doesn't list: what is known, and no more.
    expect(modelLabel(null, "", null)).toBe("Default model");
    expect(modelLabel(null, "opus", "max")).toBe("opus, max");
    expect(modelLabel(claude, "my-model", null)).toBe("my-model");
  });
  it("offers only the efforts of the chosen model", () => {
    expect(effortsOf(claude, "sonnet")).toEqual(["low", "medium", "high"]);
    expect(effortsOf(claude, "")).toEqual(["low", "high"]);
    expect(effortsOf(claude, "claude-opus-5-5")).toEqual([]);
    // Nobody knows them for a model that isn't listed: only the default is safe.
    expect(effortsOf(claude, "my-model")).toEqual([]);
  });
  it("has a word for every effort, also a new one", () => {
    expect(["low", "xhigh", "max", "ultra", "titanic"].map(effortName)).toEqual(
      ["Low", "Extra high", "Max", "Ultra", "titanic"],
    );
  });
  it("finds models by name, id and description", () => {
    const names = (query: string) =>
      findModels(claude, query).map((model) => model.id);
    expect(names("")).toEqual(["default", "sonnet", "claude-opus-5-5"]);
    expect(names("OPUS")).toEqual(["default", "claude-opus-5-5"]);
    expect(names("efficient")).toEqual(["sonnet"]);
    expect(names("5.6 son")).toEqual(["sonnet"]);
    expect(names("nothing")).toEqual([]);
  });
  it("reads an answer that isn't as expected without breaking", () => {
    expect(readOffer(null)).toEqual({ models: [], error: null });
    expect(
      readOffer({
        models: [{ id: 5 }, { id: "x" }, { id: "x", name: "twice" }],
        error: "Not signed in",
      }),
    ).toEqual({
      models: [
        {
          id: "x",
          name: "x",
          about: "",
          default: false,
          more: false,
          efforts: [],
          default_effort: null,
        },
      ],
      error: "Not signed in",
    });
  });
});
