import {render,screen,fireEvent,waitFor} from "@testing-library/react";
import {afterEach,describe,it,expect,vi} from "vitest";
vi.mock("./host",()=>({EXTENSIONS_CHANGED:"extensions-changed",EXTENSION_RUNTIME_CHANGED:"runtime-changed",extensionRuntime:new Map(),selectExtensionTheme:vi.fn()}));
import {ExtensionsPanel,type Inspection} from "./ExtensionsPanel";
import { extensionRuntime } from './host';
afterEach(() => extensionRuntime.clear());
const inspection:Inspection={id:"fixture.theme",version:"1.0.0",displayName:"Fixture theme",hash:"a".repeat(64),compatible:true,reasons:[],capabilities:["themes"],archiveBytes:100,unpackedBytes:1000};
describe("Local extension manager",()=>{
  it('shows host and local-schema failures even though those services are outside the VSIX catalogue', () => {
    extensionRuntime.set('runtime', { status: 'Extension worker shutdown was not acknowledged.', themes: [], error: true });
    extensionRuntime.set('codeswitchos.yaml-workspace-schemas', { status: 'Local YAML schemas unavailable.', themes: [], error: true });
    render(<ExtensionsPanel native={false} />);
    expect(screen.getAllByRole('alert').map(element => element.textContent)).toEqual(['Extension worker shutdown was not acknowledged.', 'Local YAML schemas unavailable.']);
  });
  it("inspects a local VSIX and installs only its exact inspected bytes",async()=>{
    const call=vi.fn(async(command:string)=>command==="choose_local_extension"?"/local/theme.vsix":command==="inspect_local_extension"?inspection:[]);
    render(<ExtensionsPanel native call={call as any}/>);fireEvent.click(screen.getByRole("button",{name:"Install VSIX…"}));
    fireEvent.click(await screen.findByRole("button",{name:"Install inspected package"}));
    await waitFor(()=>expect(call).toHaveBeenCalledWith("install_local_extension",{request:{path:"/local/theme.vsix",expectedHash:inspection.hash}}));
    expect(call.mock.calls.some(([name])=>name==="change_local_extension")).toBe(false);
  });
  it("shows unsupported capabilities before installation",async()=>{
    const call=vi.fn(async(command:string)=>command==="choose_local_extension"?"/local/node.vsix":command==="inspect_local_extension"?{...inspection,compatible:false,reasons:["Node.js extension hosts are not available."]}:[]);
    render(<ExtensionsPanel native call={call as any}/>);fireEvent.click(screen.getByRole("button",{name:"Install VSIX…"}));expect(await screen.findByRole("button",{name:"Install inspected package"})).toBeDisabled();expect(screen.getByText("Node.js extension hosts are not available.")).toBeTruthy();
  });
  it("enables an explicitly chosen installed package and exposes retained versions",async()=>{
    const call=vi.fn(async()=>[{id:inspection.id,enabled:false,selectedHash:inspection.hash,versions:[inspection,{...inspection,version:"0.9.0",hash:"b".repeat(64)}]}]);
    render(<ExtensionsPanel native call={call as any}/>);fireEvent.click(await screen.findByRole("button",{name:"Enable"}));await waitFor(()=>expect(call).toHaveBeenCalledWith("change_local_extension",{request:{id:inspection.id,action:{kind:"enable"}}}));
    fireEvent.change(screen.getByLabelText(`Version for ${inspection.id}`),{target:{value:"b".repeat(64)}});await waitFor(()=>expect(call).toHaveBeenCalledWith("change_local_extension",{request:{id:inspection.id,action:{kind:"selectVersion",hash:"b".repeat(64)}}}));
  });
});
