-- The native composer PR control. No GitHub request before the first click;
-- a write can only follow a ready plan and a distinct confirmation click.
local M = {}

function M.new(scope, request, publish, open)
	local generation = 0
	local active = nil
	local state = { stage = "idle" }
	local token = nil
	local receipt = nil

	local function put(next_state)
		state = next_state
		publish(next_state, active)
	end

	local function sync()
		local now = scope()
		local key = if now then now.key else nil
		if key ~= active then
			active = key
			generation += 1
			token = nil
			receipt = nil
			put({ stage = "idle" })
		end
		return now
	end

	local function busy(next_stage, prior)
		local s = table.clone(prior or {})
		s.stage = next_stage
		put(s)
	end

	local function safe_url(repo, url)
		if type(repo) ~= "string" or not repo:match("^[%w_.-]+/[%w_.-]+$") or type(url) ~= "string" then
			return nil
		end
		local prefix = "https://github.com/" .. repo .. "/pull/"
		if url:sub(1, #prefix):lower() == prefix:lower() and url:sub(#prefix + 1):match("^[1-9]%d*$") then
			return url
		end
		return nil
	end

	local function bind_status(reply, url)
		local n = type(url) == "string" and tonumber(url:match("/pull/(%d+)$")) or nil
		local r = reply.receipt
		receipt = if n ~= nil and reply.number == n and type(r) == "string" and #r == 36
			and r:match("^[%x-]+$") then r else nil
		return n
	end

	local function refresh()
		local now = sync()
		if not now or now.disabled_reason or not receipt or state.status_refreshing then return end
		local url = safe_url(state.repo, if state.result then state.result.url else state.existing)
		if not url or not state.number then return end
		local number = state.number
		local ticket, key = generation, active
		local waiting = table.clone(state)
		waiting.status_refreshing = true
		waiting.status_error = nil
		put(waiting)
		local function done(answer)
			local latest = sync()
			if not latest or latest.disabled_reason or key ~= active or generation ~= ticket then return end
			local next_state = table.clone(state)
			next_state.status_refreshing = nil
			if type(answer) == "table" and answer.state == "verified"
				and answer.number == number and safe_url(state.repo, answer.url) == url then
				next_state.status = answer
				next_state.status_error = nil
			else
				next_state.status = nil
				next_state.status_error = if type(answer) == "table" and type(answer.reason) == "string" then answer.reason
					else "GitHub did not confirm the current pull request status."
			end
			put(next_state)
		end
		local ok, promise = pcall(request, "chat.pr_status", { session = now.session, receipt = receipt })
		if ok and promise then
			promise:after(done, function() done(nil) end)
		else
			done(nil)
		end
	end

	local function create()
		local now = sync()
		if not now or now.disabled_reason then return end
		local preparing = state.stage == "idle"
		local submitting = state.stage == "ready" and token ~= nil and not state.existing
		if not preparing and not submitting then return end
		local params = { session = now.session, token = if submitting then token else nil }
		token = nil
		receipt = nil
		generation += 1
		local ticket, key = generation, active
		busy(if preparing then "checking" else "submitting", if submitting then state else nil)
		local function current()
			local latest = sync()
			return latest ~= nil and not latest.disabled_reason and key == active and ticket == generation
		end
		local function failed()
			if current() then
				put({ stage = "error", error = if preparing then "Could not check these branches. Try again after dismissing."
					else "GitHub did not confirm creation. Check for an existing pull request before retrying." })
			end
		end
		local ok, promise = pcall(request, if preparing then "chat.prepare_create_pr" else "chat.create_pr", params)
		if not ok or not promise then
			failed()
			return
		end
		promise:after(function(answer)
			if not current() then return end
			if type(answer) ~= "table" then
				failed()
				return
			end
			if preparing and (answer.state == "ready" or answer.state == "existing") then
				if type(answer.repo) ~= "string" or type(answer.head) ~= "string" or type(answer.base) ~= "string" then
					failed()
					return
				end
				local existing = safe_url(answer.repo, answer.url)
				if (answer.state == "existing" and not existing)
					or (answer.state == "ready" and (type(answer.title) ~= "string" or type(answer.token) ~= "string")) then
					failed()
					return
				end
				token = if answer.state == "ready" then answer.token else nil
				local number = bind_status(answer, existing)
				put({
					stage = "ready", repo = answer.repo, head = answer.head, base = answer.base,
					title = answer.title, ahead = answer.ahead, commits = answer.commits, existing = existing,
					head_sha = answer.headOid, base_sha = answer.baseOid,
					number = number, status_available = receipt ~= nil,
				})
				return
			end
			if submitting and (answer.state == "created" or answer.state == "existing") then
				local url = safe_url(state.repo, answer.url)
				if url then
					local done = table.clone(state)
					done.stage = "created"
					done.number = bind_status(answer, url)
					done.status_available = receipt ~= nil
					done.result = { url = url, existing = answer.state == "existing" }
					put(done)
					return
				end
				failed()
				return
			end
			if answer.state == "unavailable" or answer.state == "uncertain" then
				put({ stage = if answer.state == "unavailable" then "unavailable" else "error",
					disabled_reason = if type(answer.reason) == "string" then answer.reason else nil })
			else
				failed()
			end
		end, failed)
	end

	return {
		sync = sync,
		create = create,
		refresh = refresh,
		dismiss = function()
			sync()
			if state.stage == "submitting" then return end
			generation += 1
			token = nil
			receipt = nil
			put({ stage = "idle" })
		end,
		view = function()
			local now = sync()
			if not now or now.disabled_reason then return end
			local url = safe_url(state.repo, if state.result then state.result.url else state.existing)
			if url then open(url) end
		end,
	}
end

function M.control(scope): Node
	local Card = ui.component(require("@ds/pull_request_card"))
	local pr_model = ui.state("chat_pr_model", { view = { stage = "idle" } } :: any)
	local pr = M.new(scope, ui.call, function(view: any, key: string?)
		pr_model:set({ view = view, key = key })
	end, function(url: string)
		ui.invoke("open_url", url)
	end)
	ui.effect(function()
		pr.sync()
	end)
	return ui.show(function()
		return scope() ~= nil
	end, Card {
		model = function(): any
			local current = scope()
			if not current or current.disabled_reason then
				return { stage = "idle", disabled_reason = if current then current.disabled_reason else nil }
			end
			local latest = pr_model:get()
			return if latest.key == current.key then latest.view else { stage = "idle" }
		end,
		create = pr.create,
		dismiss = pr.dismiss,
		view = pr.view,
		refresh = pr.refresh,
	})

end

return M
