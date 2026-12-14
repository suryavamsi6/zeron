local function chat(): any
	local app = mount("chat_fixture.luau")
	app:resize(900, 700)
	app:command("deepseek_model_less")
	app:command("go_s3")
	app:frames(30)
	return app
end

local flag = 'role:button "DeepSeek goals"'

test("DeepSeek goal controls only draft commands; Send commits the edited objective", function()
	local app = chat()
	expect(app:has(flag)).to_be(true)
	app:click(flag)
	app:frames(10)
	app:click('role:option "Edit objective…"')
	app:frames(10)
	expect(app:text("role:textbox")).to_be("/goal edit ")
	expect(app:state("calls") or "").never.to_contain("send:")
	app:type("role:textbox", "Fix failing tests")
	app:key("Enter")
	app:frames(30)
	expect(app:state("calls")).to_contain("send:s3:/goal edit Fix failing tests")
end)

test("DeepSeek goal actions neither dispatch on selection nor replace a draft", function()
	local app = chat()
	for _, action in {
		{ "Show goal status", "/goal " },
		{ "Start a goal…", "/goal " },
		{ "Pause goal", "/goal pause" },
		{ "Resume goal", "/goal resume" },
		{ "Clear goal", "/goal clear" },
	} do
		app:click(flag)
		app:frames(10)
		app:click(`role:option "{action[1]}"`)
		app:frames(10)
		expect(app:text("role:textbox")).to_be(action[2])
		expect(app:has(flag)).to_be(false)
		expect(app:has("#mention-popover")).to_be(false)
		app:fill("role:textbox", "")
		app:frames(10)
	end
	expect(app:state("calls") or "").never.to_contain("send:")
	app:fill("role:textbox", "Keep this draft")
	app:frames(10)
	expect(app:has(flag)).to_be(false)
	expect(app:text("role:textbox")).to_be("Keep this draft")
end)

test("DeepSeek goal flag follows the selected harness and stays out of live turns and approvals", function()
	local app = chat()
	app:command("go_s2")
	app:frames(30)
	expect(app:has(flag)).to_be(false)
	app:command("go_s3")
	app:frames(30)
	expect(app:has(flag)).to_be(true)
	app:command("start_reply")
	app:frames(30)
	expect(app:has(flag)).to_be(false)
	app:command("end_reply")
	app:frames(30)
	expect(app:has(flag)).to_be(true)
	app:command("ask_approval")
	app:frames(30)
	expect(app:has(flag)).to_be(false)
end)
