//! Command-line front end for the library.

mod args;
mod book;
mod options;
mod quotes;
mod strategies;
mod surface;
mod text;

use args::Args;
use std::io::Write as _;
use std::process::ExitCode;

const HELP: &str = "\
optpricer - price options from the command line

USAGE
  optpricer <command> [--name value]...

COMMANDS
  price     Price one option            --method bs|boundary|lr|crr|fd|mc
                                        --cash-dividends 0.25:1.50,0.75:1.50
  greeks    Sensitivities, and for an American option when to exercise
  iv        Implied volatility          --price <quote>
  compare   Price one option with every method side by side
  barrier   Knock-in or knock-out       --barrier down-in|down-out|up-in|up-out
                                        --level <spot> [--rebate 0]
  asian     Option on an average price  [--fixings 12] [--average arithmetic|geometric]
  heston    A volatility that moves     --v0 --kappa --theta --xi --rho
  merton    A price that jumps          --jumps <a year> --jump-mean <change>
                                        [--jump-spread 0]
  bates     Both together               the options of heston and of merton
  strategy  Multi-leg position          --name straddle|strangle|bull-call-spread|
                                        butterfly|iron-condor|covered-call
                                        --strikes 80,90,110,120
  hedge     Sell an option and delta-hedge it in discrete steps
                                        [--rebalances 63] [--cost 0.1%]
                                        [--realised-vol <vol>] [--drift <rate>]
                                        [--jumps --jump-mean --jump-spread]
  book      Value, Greeks and risk of a whole book from a CSV of positions
                                        --file <type,style,strike,expiry,
                                                quantity,price>
                                        [--days 7] [--confidence 99%]
  explain   Why a book gained or lost between two moments
                                        --file <before> --later-file <after>
                                        --later-spot <spot> [--later-rate <rate>]
  parity    Interest rate, dividend yield and forward prices behind the prices
            of European calls and puts  --file <type,strike,expiry,price>
  surface   Volatility surface from the same file, with arbitrage checks
  fit       How well Heston, Merton and Bates explain it, and with what parameters
  smile     The volatility of each quote in it, and of the fitted models
  chances   How likely the quotes make each final share price
                                        [--levels 90,110]
  index     The volatility that all of them expect together, as in India VIX
                                        [--days 30]
  strategy  A position as above, opened at these prices
                                        --name --strikes [--at 58d]
            These seven read --spot, --rate and --dividend from the quotes if
            they are missing. The file can also be the option table of an
            exchange, with the calls left of the strike and the puts right of it.
            Then say when they expire   --file <table> --expiry 30d
            Several expiries at once    --file <one>,<other> --expiry 30d,58d

MARKET AND CONTRACT
  --spot 100      Price of the underlying
  --strike 100    Strike price
  --expiry 0.5    Years to expiry; 90d means 90 days
  --vol 0.2       Annual volatility; 20% works too
  --rate 0        Interest rate, continuously compounded
  --dividend 0    Dividend yield, continuously compounded
  --type call     call or put
  --style european   european or american

ACCURACY
  --steps         Tree steps (1001) or simulated time steps (50)
  --paths 200000  Simulated paths
  --seed 42       Random seed

EXAMPLE
  optpricer price --type put --style american --spot 36 --strike 40 \\
                  --rate 6% --vol 20% --expiry 1
";

type CliResult<T> = Result<T, String>;

fn run(raw: &[String]) -> CliResult<String> {
    let Some((command, rest)) = raw.split_first() else {
        return Ok(HELP.into());
    };
    if rest.iter().any(|a| a == "--help" || a == "-h") {
        return Ok(HELP.into());
    }
    let handler = match command.as_str() {
        "help" | "--help" | "-h" => return Ok(HELP.into()),
        "--version" | "-V" => {
            return Ok(concat!("optpricer ", env!("CARGO_PKG_VERSION"), "\n").into())
        }
        "price" => options::price,
        "greeks" => options::greeks,
        "iv" => options::iv,
        "compare" => options::compare,
        "barrier" => options::barrier,
        "asian" => options::asian,
        "heston" => options::heston,
        "merton" => options::merton,
        "bates" => options::bates,
        "strategy" => strategies::strategy,
        "hedge" => options::hedge,
        "book" => book::book,
        "explain" => book::explain,
        "parity" => quotes::parity,
        "surface" => surface::surface,
        "smile" => surface::smile,
        "fit" => surface::fit,
        "chances" => surface::chances,
        "index" => surface::index,
        other => return Err(format!("unknown command `{other}`; try `optpricer help`")),
    };
    handler(Args::parse(rest)?)
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    match run(&raw) {
        Ok(text) => {
            // A closed pipe (for example `| head`) is not an error.
            let _ = std::io::stdout().write_all(text.as_bytes());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn read_file(path: &str) -> CliResult<String> {
    std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}
