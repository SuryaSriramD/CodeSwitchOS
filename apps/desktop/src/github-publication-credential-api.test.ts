import { describe, it, expect, vi } from "vitest";
import { createGithubPublicationCredentialApi } from "./github-publication-credential-api";
const original = "11111111-1111-4111-8111-111111111111";
const connection = "22222222-2222-4222-8222-222222222222";
const view = () => ({ original, connection, profile: "github.publish.v1", owner: "org", repository: "repo", phase: "retained", stopped: false, threadAttached: false, startReleased: false, workerReturned: false, registeredInThisApp: false, originalThreadJoined: null });
describe("external native setup metadata adapter", () => {
  it("sends repository labels only, with native original IDs on later calls", async () => {
    const invoke = vi.fn().mockResolvedValue(view()); const api = createGithubPublicationCredentialApi(invoke);
    await api.prepare({owner:"ORG",repository:"Repo"}); await api.submit(original); await api.status(original); await api.stop(original);
    expect(invoke.mock.calls).toEqual([["prepare_github_publication_credential",{request:{owner:"org",repository:"repo"}}],["submit_github_publication_credential",{original}],["github_publication_credential_status",{original}],["cancel_github_publication_credential",{original}]]);
  });
  it("rejects secret, URL and unknown request fields before IPC", async () => {
    const invoke = vi.fn(); const api = createGithubPublicationCredentialApi(invoke);
    for (const request of [{owner:"org",repository:"repo",token:"secret"},{owner:"https://github.com/org",repository:"repo"},{owner:"org",repository:"../repo"}]) await expect(api.prepare(request)).rejects.toThrow();
    await expect(api.submit("not-an-original")).rejects.toThrow(); expect(invoke).not.toHaveBeenCalled();
  });
  it("rejects unknown and secret fields in native replies", async () => {
    const invoke=vi.fn().mockResolvedValue({...view(),token:"secret"});const api=createGithubPublicationCredentialApi(invoke);
    await expect(api.status(original)).rejects.toThrow();
  });
  it("retains immutable original identity across every metadata method", async () => {
    const invoke=vi.fn().mockResolvedValue(view());const api=createGithubPublicationCredentialApi(invoke);
    await api.prepare({owner:"org",repository:"repo"});
    for (const field of ["connection","owner","repository"] as const) {
      invoke.mockResolvedValue({...view(),[field]:field==="connection"?"33333333-3333-4333-8333-333333333333":"other"});
      await expect(api.submit(original)).rejects.toThrow(); await expect(api.status(original)).rejects.toThrow();
      invoke.mockResolvedValue([{...view(),[field]:field==="connection"?"33333333-3333-4333-8333-333333333333":"other"}]); await expect(api.list()).rejects.toThrow();
    }
  });
  it("refuses wrong originals, inconsistent phases, false join claims, and list duplicates", async () => {
    const invoke=vi.fn();const api=createGithubPublicationCredentialApi(invoke);
    for (const value of [{...view(),original:connection},{...view(),startReleased:true},{...view(),registeredInThisApp:true},{...view(),originalThreadJoined:true}]) {invoke.mockResolvedValue(value);await expect(api.status(original)).rejects.toThrow();}
    for (const list of [[view(),view()],Array.from({length:17},view)]) {invoke.mockResolvedValue(list);await expect(api.list()).rejects.toThrow();}
  });
  it("an empty list does not authorize rebinding a previously retained original", async () => {
    const invoke=vi.fn().mockResolvedValue([view()]);const api=createGithubPublicationCredentialApi(invoke);await api.list();invoke.mockResolvedValue([]);expect(await api.list()).toEqual([]);
    invoke.mockResolvedValue({...view(),repository:"different"});await expect(api.status(original)).rejects.toThrow();
  });
});

it("refuses read-profile metadata and never submits an unretained original", async () => {
  const invoke = vi.fn().mockResolvedValue(view()); const api = createGithubPublicationCredentialApi(invoke);
  await expect(api.submit(original)).rejects.toThrow(); expect(invoke).not.toHaveBeenCalled();
  for (const profile of [undefined, "github.read.v1"]) { invoke.mockResolvedValue({ ...view(), profile }); await expect(api.status(original)).rejects.toThrow(); }
});
