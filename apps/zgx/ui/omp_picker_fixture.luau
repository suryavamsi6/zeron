local ds = require("@ds")
ds.setup()
local ModelPicker = require("@ds/model_picker")

local browse_calls = ui.state("omp_fixture_browse_calls", 0)
return ui.column {
	w_full = true,
	h_full = true,
	p = "$space.4",
	ModelPicker {
		model = ui.state("omp_fixture_model", nil :: string?),
		browse_omp = {
			available = function() return true end,
			open = function() browse_calls:set(browse_calls:peek() + 1) end,
		},
		effort = ui.state("omp_fixture_effort", nil :: string?),
		harnesses = {
			{ id = "omp", label = "Oh My Pi", mark = "openai" },
			{ id = "codex", label = "Codex", mark = "openai" },
		},
		models = {
			{ value = "omp/openai/engine/z-2", label = "Zebra", harness = "omp", provider = { id = "openai", name = "OpenAI" } },
			{ value = "omp/open-router/engine/z-2", label = "Router Zebra", harness = "omp", provider = { id = "open-router", name = "OpenRouter" } },
			{ value = "omp/openai/alpha", label = "Aardvark", harness = "omp", provider = { id = "openai", name = "OpenAI" } },
			{ value = "omp/default", label = "Oh My Pi default", harness = "omp" },
			{ value = "codex/sample", label = "openai/Zebra", harness = "codex" },
		},
	},
}
