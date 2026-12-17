import { create } from "zustand";
import type { FormFileEntry, HeaderEntry } from "@aiproxy/shared-types";
import type { BodyType, RawLanguage } from "./types";
export { type BodyType, type RawLanguage } from "./types";

export const RAW_LANGUAGE_CONTENT_TYPE: Record<RawLanguage, string> = {
  text: "text/plain",
  json: "application/json",
  xml: "application/xml",
  html: "text/html",
  javascript: "application/javascript",
};

export const URLENCODED_CONTENT_TYPE = "application/x-www-form-urlencoded";

export const RAW_LANGUAGES = [
  { value: "text", labelKey: "composePage.rawLanguages.text" },
  { value: "json", labelKey: "composePage.rawLanguages.json" },
  { value: "xml", labelKey: "composePage.rawLanguages.xml" },
  { value: "html", labelKey: "composePage.rawLanguages.html" },
  { value: "javascript", labelKey: "composePage.rawLanguages.javascript" },
] as const satisfies ReadonlyArray<{ value: RawLanguage; labelKey: string }>;

type ComposeEditorState = {
  method: string;
  url: string;
  headers: HeaderEntry[];
  body: string;
  /**
   * True when a captured non-text (base64-only) request body was loaded.
   * The body is shown read-only and sent unchanged from `bodyBase64`.
   */
  bodyReadOnly: boolean;
  bodyBase64: string | undefined;
  bodySizeBytes: number | undefined;
  bodyMimeType: string | undefined;
  bodyType: BodyType;
  rawLanguage: RawLanguage;
  formDataEntries: HeaderEntry[];
  urlEncodedEntries: HeaderEntry[];
  formFiles: FormFileEntry[];
  activeTab: "headers" | "body" | "query";
  setMethod: (method: string) => void;
  setUrl: (url: string) => void;
  setHeaders: (headers: HeaderEntry[]) => void;
  setBody: (body: string) => void;
  setBodyType: (bodyType: BodyType) => void;
  setRawLanguage: (rawLanguage: RawLanguage) => void;
  setFormDataEntries: (entries: HeaderEntry[]) => void;
  setUrlEncodedEntries: (entries: HeaderEntry[]) => void;
  setFormFiles: (files: FormFileEntry[]) => void;
  setActiveTab: (tab: "headers" | "body" | "query") => void;
  loadFromSession: (data: {
    bodyType?: BodyType;
    bodyBase64?: string;
    bodyReadOnly?: boolean;
    bodySizeBytes?: number;
    bodyMimeType?: string;
    formFiles?: FormFileEntry[];
    formDataEntries?: HeaderEntry[];
    method: string;
    rawLanguage?: RawLanguage;
    url: string;
    urlEncodedEntries?: HeaderEntry[];
    headers: HeaderEntry[];
    body?: string;
  }) => void;
  reset: () => void;
};

const INITIAL_STATE = {
  method: "GET",
  url: "",
  headers: [] as HeaderEntry[],
  body: "",
  bodyReadOnly: false,
  bodyBase64: undefined,
  bodySizeBytes: undefined,
  bodyMimeType: undefined,
  bodyType: "none" as BodyType,
  rawLanguage: "json" as RawLanguage,
  formDataEntries: [] as HeaderEntry[],
  urlEncodedEntries: [] as HeaderEntry[],
  formFiles: [] as FormFileEntry[],
  activeTab: "headers" as const,
};

// Any explicit body edit leaves read-only binary mode so stale base64 bytes can
// never be sent alongside newly edited text/form content.
const CLEAR_READ_ONLY_BINARY = {
  bodyReadOnly: false,
  bodyBase64: undefined,
  bodySizeBytes: undefined,
  bodyMimeType: undefined,
} as const;

export const useComposeEditorStore = create<ComposeEditorState>((set) => ({
  ...INITIAL_STATE,
  setMethod: (method) => set({ method }),
  setUrl: (url) => set({ url }),
  setHeaders: (headers) => set({ headers }),
  setBody: (body) => set({ body, ...CLEAR_READ_ONLY_BINARY }),
  setBodyType: (bodyType) => set({ bodyType, ...CLEAR_READ_ONLY_BINARY }),
  setRawLanguage: (rawLanguage) => set({ rawLanguage }),
  setFormDataEntries: (formDataEntries) => set({ formDataEntries, ...CLEAR_READ_ONLY_BINARY }),
  setUrlEncodedEntries: (urlEncodedEntries) =>
    set({ urlEncodedEntries, ...CLEAR_READ_ONLY_BINARY }),
  setFormFiles: (formFiles) => set({ formFiles, ...CLEAR_READ_ONLY_BINARY }),
  setActiveTab: (activeTab) => set({ activeTab }),
  loadFromSession: (data) => {
    // A base64-only captured body cannot be represented as editable text
    // without corrupting it, so keep it read-only and preserve the exact bytes.
    const bodyReadOnly = data.bodyReadOnly === true && data.bodyBase64 !== undefined;
    const body = bodyReadOnly ? "" : (data.body ?? "");
    const bodyType = bodyReadOnly ? "raw" : (data.bodyType ?? (body ? "raw" : "none"));

    return set({
      method: data.method,
      url: data.url,
      headers: [...data.headers],
      body,
      bodyReadOnly,
      bodyBase64: bodyReadOnly ? data.bodyBase64 : undefined,
      bodySizeBytes: bodyReadOnly ? data.bodySizeBytes : undefined,
      bodyMimeType: bodyReadOnly ? data.bodyMimeType : undefined,
      bodyType,
      rawLanguage: data.rawLanguage ?? "json",
      formDataEntries: data.formDataEntries ? [...data.formDataEntries] : [],
      urlEncodedEntries: data.urlEncodedEntries ? [...data.urlEncodedEntries] : [],
      formFiles: data.formFiles ? [...data.formFiles] : [],
      activeTab: bodyReadOnly ? "body" : bodyType === "none" ? "headers" : "body",
    });
  },
  reset: () => set(INITIAL_STATE),
}));
