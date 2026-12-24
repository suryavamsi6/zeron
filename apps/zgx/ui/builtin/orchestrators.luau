-- Static app-side module; lazy, gated by @account/plugins.
local PARTS: { [string]: string } = {
	orchestration = "../account/orchestration",
	actions = "../screens/orchestrator/actions",
	dialogs = "../screens/orchestrator/dialogs",
	orchestrator_page = "../screens/orchestrator/page",
	control_page = "../screens/control/page",
	progress = "../screens/control/progress",
	settings_page = "../screens/settings/orchestration",
	data = "../ds/orch_data",
	decide = "../ds/orch_decide",
	name = "../ds/orch_name",
	hue = "../ds/orch_hue",
	map = "../ds/orch_map",
	ref = "../ds/orch_ref",
	injected = "../ds/orch_injected",
	reports = "../ds/orch_reports",
	hold = "../ds/hold",
	demos = "../demos/orchestration",
	demo_board = "../demos/orch_board",
	demo_crew = "../demos/orch_crew",
	demo_reports = "../demos/orch_reports",
	demo_live = "../demos/orch_live",
	proof = "./orchestrators_proof",
}

return setmetatable({}, {
	__index = function(self: any, name: string): any
		local path = PARTS[name]
		if not path then
			return nil
		end
		local part = (require :: any)(path)
		rawset(self, name, part)
		return part
	end,
})
