//! `dolton-agent`: the commands that run a workspace, under the name of before. The same
//! commands are in `dolton` (`dolton open <folder>`); see `dolton_agent::server`.

fn main() -> anyhow::Result<()> {
    dolton_agent::server::main_from(std::env::args_os())
}
