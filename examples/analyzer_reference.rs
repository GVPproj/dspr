use clap::ValueEnum;
use dspr::probe::Analyzer;

fn main() {
    println!("| Analyzer | Signals | Where to check | Output metrics |");
    println!("| --- | --- | --- | --- |");
    for analyzer in Analyzer::value_variants() {
        let name = serde_json::to_value(analyzer).unwrap();
        let signal = serde_json::to_value(analyzer.required_signal()).unwrap();
        let (section, metrics) = analyzer.assertions();
        println!(
            "| `{}` | {} | `{section}` | `{}` |",
            name.as_str().unwrap(),
            signal.as_str().unwrap_or("all"),
            metrics.join("`, `")
        );
    }
}
