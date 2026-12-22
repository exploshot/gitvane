/*
 * Copyright (C) the libgit2 contributors. All rights reserved.
 *
 * This file is part of libgit2, distributed under the GNU GPL v2 with
 * a Linking Exception. For full terms see the included COPYING file.
 */

#include "ssh_exec.h"

#ifdef GIT_SSH_EXEC

#include "common.h"

#include "config.h"
#include "net.h"
#include "path.h"
#include "futils.h"
#include "process.h"
#include "transports/smart.h"
#include "git2/sys/transport.h"

#define SSH_EXEC_POLL_MS 20
#define SSH_EXEC_CLOSE_GRACE_MS 2000
#define SSH_EXEC_FINAL_DRAINS 64

typedef struct {
	git_smart_subtransport_stream parent;
} ssh_exec_subtransport_stream;

typedef struct {
	git_smart_subtransport parent;
	git_transport *owner;

	ssh_exec_subtransport_stream *current_stream;

	char *cmd_uploadpack;
	char *cmd_receivepack;

	git_smart_service_t action;
	git_process *process;

	bool configured;
	bool finished;
	git_ssh_exec_options opts;
	git_vector env;
} ssh_exec_subtransport;

static void *ssh_exec_payload(ssh_exec_subtransport *transport)
{
	return ((transport_smart *)transport->owner)->connect_opts.callbacks.payload;
}

#ifndef GIT_WIN32
static bool ssh_exec_drain_err(ssh_exec_subtransport *transport, bool report)
{
	char data[4096];
	ssize_t len = git_process_read_err(transport->process, data, sizeof(data));

	if (len <= 0) {
		git_error_clear();
		git_process_close_err(transport->process);
		return false;
	}

	if (report && transport->opts.error_output)
		transport->opts.error_output(
			data, (size_t)len, ssh_exec_payload(transport));

	return true;
}

static int ssh_exec_poll(
	ssh_exec_subtransport *transport,
	uint64_t since)
{
	p_pid_t pid;

	if (!transport->opts.poll)
		return 0;

	if (git_process_id(&pid, transport->process) < 0)
		return -1;

	return transport->opts.poll((int)pid,
		(unsigned int)(git_time_monotonic() - since),
		ssh_exec_payload(transport));
}

static void ssh_exec_finish(ssh_exec_subtransport *transport, bool report)
{
	git_process_result result = GIT_PROCESS_RESULT_INIT;
	uint64_t since = git_time_monotonic();
	unsigned int ready, i;
	bool exited = false;

	if (!transport->process || transport->finished)
		return;

	transport->finished = true;
	git_process_close_in(transport->process);

	if (!report)
		git_process_close_out(transport->process);

	while (!exited) {
		char discard[4096];

		if (git_process_wait_io(&ready, transport->process,
				GIT_PROCESS_STDERR |
				(report ? GIT_PROCESS_STDOUT : 0),
				SSH_EXEC_POLL_MS) < 0)
			break;

		if (ready & GIT_PROCESS_STDERR)
			ssh_exec_drain_err(transport, report);

		if ((ready & GIT_PROCESS_STDOUT) &&
		    git_process_read(transport->process,
				discard, sizeof(discard)) <= 0) {
			git_error_clear();
			git_process_close_out(transport->process);
		}

		if (git_process_try_wait(&result, &exited, transport->process) < 0)
			break;

		if (!exited &&
		    (report && transport->opts.poll ?
		     ssh_exec_poll(transport, since) < 0 :
		     git_time_monotonic() - since > SSH_EXEC_CLOSE_GRACE_MS)) {
			git_process_kill_group(transport->process);
			git_process_wait(&result, transport->process);
			break;
		}
	}

	for (i = 0; i < SSH_EXEC_FINAL_DRAINS; i++) {
		if (git_process_wait_io(&ready, transport->process,
				GIT_PROCESS_STDERR, 0) < 0 ||
		    !(ready & GIT_PROCESS_STDERR) ||
		    !ssh_exec_drain_err(transport, report))
			break;
	}

	if (report && transport->opts.exited)
		transport->opts.exited(result.exitcode, result.signal,
			ssh_exec_payload(transport));
}

static int ssh_exec_await(
	ssh_exec_subtransport *transport,
	unsigned int wanted)
{
	uint64_t since = git_time_monotonic();
	unsigned int ready;

	for (;;) {
		if (git_process_wait_io(&ready, transport->process,
				wanted | GIT_PROCESS_STDERR,
				SSH_EXEC_POLL_MS) < 0)
			return -1;

		if (ready & wanted)
			return 0;

		if ((ready & GIT_PROCESS_STDERR) &&
		    ssh_exec_drain_err(transport, true))
			since = git_time_monotonic();

		if (ssh_exec_poll(transport, since) < 0) {
			git_process_result result = GIT_PROCESS_RESULT_INIT;

			git_process_kill_group(transport->process);
			git_process_wait(&result, transport->process);
			transport->finished = true;
			git_error_set(GIT_ERROR_SSH, "ssh transport aborted");
			return GIT_EUSER;
		}
	}
}
#endif

static int ssh_exec_subtransport_stream_read(
	git_smart_subtransport_stream *s,
	char *buffer,
	size_t buf_size,
	size_t *bytes_read)
{
	ssh_exec_subtransport *transport;
	ssh_exec_subtransport_stream *stream = (ssh_exec_subtransport_stream *)s;
	ssize_t ret;

	GIT_ASSERT_ARG(stream);
	GIT_ASSERT(stream->parent.subtransport);

	transport = (ssh_exec_subtransport *)stream->parent.subtransport;

#ifndef GIT_WIN32
	{
		int error = ssh_exec_await(transport, GIT_PROCESS_STDOUT);

		if (error < 0)
			return error;
	}
#endif

	if ((ret = git_process_read(transport->process, buffer, buf_size)) < 0) {
		return (int)ret;
	}

#ifndef GIT_WIN32
	if (ret == 0)
		ssh_exec_finish(transport, true);
#endif

	*bytes_read = (size_t)ret;
	return 0;
}

static int ssh_exec_subtransport_stream_write(
        git_smart_subtransport_stream *s,
        const char *buffer,
        size_t len)
{
	ssh_exec_subtransport *transport;
	ssh_exec_subtransport_stream *stream = (ssh_exec_subtransport_stream *)s;
	ssize_t ret;

	GIT_ASSERT(stream && stream->parent.subtransport);

	transport = (ssh_exec_subtransport *)stream->parent.subtransport;

#ifndef GIT_WIN32
	if (transport->finished) {
		git_error_set(GIT_ERROR_NET, "the remote closed the SSH connection");
		return GIT_EEOF;
	}
#endif

	while (len > 0) {
#ifndef GIT_WIN32
		if ((ret = git_process_write_some(transport->process, buffer, len)) < 0) {
			git_error *write_error;

			git_error_save(&write_error);
			ssh_exec_finish(transport, true);
			git_error_restore(write_error);
			return (int)ret;
		}

		if (ret == 0) {
			int error = ssh_exec_await(transport, GIT_PROCESS_STDIN);

			if (error < 0)
				return error;
		}
#else
		if ((ret = git_process_write(transport->process, buffer, len)) < 0)
			return (int)ret;
#endif

		buffer += ret;
		len -= ret;
	}

	return 0;
}

static void ssh_exec_subtransport_stream_free(git_smart_subtransport_stream *s)
{
	ssh_exec_subtransport_stream *stream = (ssh_exec_subtransport_stream *)s;

	git__free(stream);
}

static int ssh_exec_subtransport_stream_init(
	ssh_exec_subtransport_stream **out,
	ssh_exec_subtransport *transport)
{
	GIT_ASSERT_ARG(out);

	*out = git__calloc(sizeof(ssh_exec_subtransport_stream), 1);
	GIT_ERROR_CHECK_ALLOC(*out);

	(*out)->parent.subtransport = &transport->parent;
	(*out)->parent.read = ssh_exec_subtransport_stream_read;
	(*out)->parent.write = ssh_exec_subtransport_stream_write;
	(*out)->parent.free = ssh_exec_subtransport_stream_free;

	return 0;
}

GIT_INLINE(int) ensure_transport_state(
	ssh_exec_subtransport *transport,
	git_smart_service_t expected,
	git_smart_service_t next)
{
	if (transport->action != expected && transport->action != next) {
		git_error_set(GIT_ERROR_NET, "invalid transport state");

		return -1;
	}

	return 0;
}

static int normalize_ssh_path(
	git_net_url *url,
	const char *sshpath,
	bool percent_encoded)
{
	git_str decoded = GIT_STR_INIT;
	const char *source = url->path;
	size_t i;
	int error;

	if (percent_encoded) {
		const char *authority = strstr(sshpath, "://");

		GIT_ASSERT(authority);

		if ((source = strchr(authority + strlen("://"), '/')) == NULL)
			source = "/";

		error = git_str_decode_percent(&decoded, source, strlen(source));
	} else {
		error = git_str_puts(&decoded, source);
	}

	if (error < 0)
		goto done;

	for (i = 0; i < decoded.size; i++) {
		if ((unsigned char)decoded.ptr[i] < 0x20 || decoded.ptr[i] == 0x7f) {
			git_error_set(GIT_ERROR_NET, "invalid url: path contains control characters");
			error = GIT_EINVALIDSPEC;
			goto done;
		}
	}

	if (decoded.size > 1 && decoded.ptr[0] == '/' && decoded.ptr[1] == '~')
		git_str_consume_bytes(&decoded, 1);

	git__free(url->path);
	url->path = git_str_detach(&decoded);

done:
	git_str_dispose(&decoded);
	return error;
}

static int get_ssh_cmdline(
	git_vector *args,
	bool *use_shell,
	ssh_exec_subtransport *transport,
	git_net_url *url,
	const char *command)
{
	git_remote *remote = ((transport_smart *)transport->owner)->owner;
	git_repository *repo = remote->repo;
	git_config *cfg = NULL;
	git_str ssh_cmd = GIT_STR_INIT, url_and_host = GIT_STR_INIT,
		remote_cmd = GIT_STR_INIT;
	const char *default_ssh_cmd = "ssh";
	int error;

	/*
	 * Safety check: like git, we forbid paths that look like an
	 * option as that could lead to injection to ssh that can make
	 * us do unexpected things
	 */
	if (git_process__is_cmdline_option(url->username)) {
		git_error_set(GIT_ERROR_NET, "cannot ssh: username '%s' is ambiguous with command-line option", url->username);
		return -1;
	} else if (git_process__is_cmdline_option(url->host)) {
		git_error_set(GIT_ERROR_NET, "cannot ssh: host '%s' is ambiguous with command-line option", url->host);
		return -1;
	} else if (git_process__is_cmdline_option(url->path)) {
		git_error_set(GIT_ERROR_NET, "cannot ssh: path '%s' is ambiguous with command-line option", url->path);
		return -1;
	}

	if (!transport->configured &&
	    (error = git_repository_config_snapshot(&cfg, repo)) < 0)
		return error;

	if (transport->configured) {
		*use_shell = transport->opts.command_is_shell != 0;

		if ((error = git_str_puts(&ssh_cmd, transport->opts.command)) < 0)
			goto done;
	}
	else if ((error = git__getenv(&ssh_cmd, "GIT_SSH_COMMAND")) == 0)
		*use_shell = true;
	else if (error != GIT_ENOTFOUND)
		goto done;
	else if ((error = git__getenv(&ssh_cmd, "GIT_SSH")) == 0)
		*use_shell = false;
	else if (error != GIT_ENOTFOUND)
		goto done;
	else if ((error = git_config__get_string_buf(&ssh_cmd, cfg, "core.sshcommand")) < 0 && error != GIT_ENOTFOUND)
		goto done;

	git_error_clear();

	if (!ssh_cmd.size &&
	    git_str_puts(&ssh_cmd, default_ssh_cmd) < 0)
		goto done;

	if ((error = git_vector_insert(args, git_str_detach(&ssh_cmd))) < 0)
		goto done;

	if (url->port_specified) {
		char *p = git__strdup("-p");
		char *port = git__strdup(url->port);

		if (!p || !port ||
		    (error = git_vector_insert(args, p)) < 0 ||
		    (error = git_vector_insert(args, port)) < 0)
			goto done;
	}

	if (url->username) {
		if ((error = git_str_puts(&url_and_host, url->username)) < 0 ||
		    (error = git_str_putc(&url_and_host, '@')) < 0)
			goto done;
	}

	if ((error = git_str_puts(&url_and_host, url->host)) < 0 ||
	    (error = git_vector_insert(args, git_str_detach(&url_and_host))) < 0)
		goto done;

	if ((error = git_str_puts(&remote_cmd, command)) < 0 ||
	    (error = git_str_puts(&remote_cmd, " '")) < 0 ||
	    (error = git_str_puts_escaped(&remote_cmd, url->path, "'!", "'\\", "'")) < 0 ||
	    (error = git_str_puts(&remote_cmd, "'")) < 0 ||
	    (error = git_vector_insert(args, git_str_detach(&remote_cmd))) < 0)
		goto done;

done:
	git_str_dispose(&ssh_cmd);
	git_str_dispose(&url_and_host);
	git_str_dispose(&remote_cmd);
	git_config_free(cfg);
	return error;
}

static int start_ssh(
	ssh_exec_subtransport *transport,
	git_smart_service_t action,
	const char *sshpath)
{
	const char *env[] = { "GIT_DIR=" };

	git_process_options process_opts = GIT_PROCESS_OPTIONS_INIT;
	git_net_url url = GIT_NET_URL_INIT;
	git_vector args = GIT_VECTOR_INIT;
	bool use_shell = false;
	const char *command;
	bool is_url;
	int error;

	process_opts.capture_in = 1;
	process_opts.capture_out = 1;
	process_opts.capture_err = 0;

	switch (action) {
	case GIT_SERVICE_UPLOADPACK_LS:
		command = transport->cmd_uploadpack ?
		          transport->cmd_uploadpack : "git-upload-pack";
		break;
	case GIT_SERVICE_RECEIVEPACK_LS:
		command = transport->cmd_receivepack ?
		          transport->cmd_receivepack : "git-receive-pack";
		break;
	default:
		git_error_set(GIT_ERROR_NET, "invalid action");
		error = -1;
		goto done;
	}

	is_url = git_net_str_is_url(sshpath);

	if (is_url)
		error = git_net_url_parse(&url, sshpath);
	else
		error = git_net_url_parse_scp(&url, sshpath);

	if (error < 0 || (error = normalize_ssh_path(&url, sshpath, is_url)) < 0)
		goto done;

	if ((error = get_ssh_cmdline(&args, &use_shell,
			transport, &url, command)) < 0)
		goto done;

	process_opts.use_shell = use_shell;

	transport->finished = false;

	if (transport->configured) {
		process_opts.capture_err = 1;
		process_opts.exclude_env = 1;
		process_opts.cwd = (char *)transport->opts.cwd;
		process_opts.new_session = transport->opts.detach_terminal != 0;
		process_opts.new_group = transport->opts.detach_terminal == 0;
	}

	if ((error = git_process_new(&transport->process,
	     (const char **)args.contents, args.length,
	     transport->configured ? (const char **)transport->env.contents : env,
	     transport->configured ? transport->env.length : ARRAY_SIZE(env),
	     &process_opts)) < 0 ||
	    (error = git_process_start(transport->process)) < 0) {
		git_process_free(transport->process);
		transport->process = NULL;
		goto done;
	}

done:
	git_vector_dispose_deep(&args);
	git_net_url_dispose(&url);
	return error;
}

static int ssh_exec_subtransport_action(
	git_smart_subtransport_stream **out,
	git_smart_subtransport *t,
	const char *sshpath,
	git_smart_service_t action)
{
	ssh_exec_subtransport *transport = (ssh_exec_subtransport *)t;
	ssh_exec_subtransport_stream *stream = NULL;
	git_smart_service_t expected;
	int error;

	switch (action) {
	case GIT_SERVICE_UPLOADPACK_LS:
	case GIT_SERVICE_RECEIVEPACK_LS:
		if ((error = ensure_transport_state(transport, 0, 0)) < 0 ||
		    (error = ssh_exec_subtransport_stream_init(&stream, transport)) < 0 ||
		    (error = start_ssh(transport, action, sshpath)) < 0)
		    goto on_error;

		transport->current_stream = stream;
		break;

	case GIT_SERVICE_UPLOADPACK:
	case GIT_SERVICE_RECEIVEPACK:
		expected = (action == GIT_SERVICE_UPLOADPACK) ?
			GIT_SERVICE_UPLOADPACK_LS : GIT_SERVICE_RECEIVEPACK_LS;

		if ((error = ensure_transport_state(transport, expected, action)) < 0)
			goto on_error;

		break;

	default:
		git_error_set(GIT_ERROR_INVALID, "invalid service request");
		goto on_error;
	}

	transport->action = action;
	*out = &transport->current_stream->parent;

	return 0;

on_error:
	if (stream != NULL)
		ssh_exec_subtransport_stream_free(&stream->parent);

	return -1;
}

static int ssh_exec_subtransport_close(git_smart_subtransport *t)
{
	ssh_exec_subtransport *transport = (ssh_exec_subtransport *)t;

	if (transport->process) {
#ifndef GIT_WIN32
		ssh_exec_finish(transport, false);
#endif
		git_process_close(transport->process);
		git_process_free(transport->process);
		transport->process = NULL;
	}

	transport->action = 0;

	return 0;
}

static void ssh_exec_subtransport_free(git_smart_subtransport *t)
{
	ssh_exec_subtransport *transport = (ssh_exec_subtransport *)t;

	git__free(transport->cmd_uploadpack);
	git__free(transport->cmd_receivepack);
	git__free((char *)transport->opts.command);
	git__free((char *)transport->opts.cwd);
	git_vector_dispose_deep(&transport->env);
	git__free(transport);
}

static int ssh_exec_configure(
	ssh_exec_subtransport *transport,
	const git_ssh_exec_options *options)
{
	size_t i;

	transport->opts = *options;
	transport->opts.cwd = NULL;
	transport->opts.env = NULL;
	transport->opts.upload_pack = NULL;
	transport->opts.receive_pack = NULL;
	transport->opts.command = git__strdup(options->command);
	GIT_ERROR_CHECK_ALLOC(transport->opts.command);

	if (options->cwd) {
		transport->opts.cwd = git__strdup(options->cwd);
		GIT_ERROR_CHECK_ALLOC(transport->opts.cwd);
	}

	for (i = 0; i < options->env_count; i++) {
		char *entry = git__strdup(options->env[i]);
		GIT_ERROR_CHECK_ALLOC(entry);

		if (git_vector_insert(&transport->env, entry) < 0)
			return -1;
	}

	if (options->upload_pack) {
		transport->cmd_uploadpack = git__strdup(options->upload_pack);
		GIT_ERROR_CHECK_ALLOC(transport->cmd_uploadpack);
	}

	if (options->receive_pack) {
		transport->cmd_receivepack = git__strdup(options->receive_pack);
		GIT_ERROR_CHECK_ALLOC(transport->cmd_receivepack);
	}

	transport->configured = true;
	return 0;
}

int git_transport_ssh_exec(
	git_transport **out,
	git_remote *owner,
	const git_ssh_exec_options *options)
{
	git_smart_subtransport_definition definition = {
		git_smart_subtransport_ssh_exec, 0, NULL
	};

	GIT_ASSERT_ARG(options && options->command);

	definition.param = (void *)options;
	return git_transport_smart(out, owner, &definition);
}

int git_smart_subtransport_ssh_exec(
	git_smart_subtransport **out,
	git_transport *owner,
	void *payload)
{
	ssh_exec_subtransport *transport;

	if (!payload) {
		git_error_set(GIT_ERROR_SSH, "ssh requires explicit exec options");
		return -1;
	}

	transport = git__calloc(sizeof(ssh_exec_subtransport), 1);
	GIT_ERROR_CHECK_ALLOC(transport);

	transport->owner = owner;
	transport->parent.action = ssh_exec_subtransport_action;
	transport->parent.close = ssh_exec_subtransport_close;
	transport->parent.free = ssh_exec_subtransport_free;

	if (ssh_exec_configure(transport, payload) < 0) {
		ssh_exec_subtransport_free(&transport->parent);
		return -1;
	}

	*out = (git_smart_subtransport *) transport;
	return 0;
}

int git_smart_subtransport_ssh_exec_set_paths(
	git_smart_subtransport *subtransport,
	const char *cmd_uploadpack,
	const char *cmd_receivepack)
{
	ssh_exec_subtransport *t = (ssh_exec_subtransport *)subtransport;

	git__free(t->cmd_uploadpack);
	git__free(t->cmd_receivepack);

	t->cmd_uploadpack = git__strdup(cmd_uploadpack);
	GIT_ERROR_CHECK_ALLOC(t->cmd_uploadpack);

	t->cmd_receivepack = git__strdup(cmd_receivepack);
	GIT_ERROR_CHECK_ALLOC(t->cmd_receivepack);

	return 0;
}

#endif
