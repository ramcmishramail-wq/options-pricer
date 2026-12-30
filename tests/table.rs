//! Reading option prices from lists and from the tables of exchanges. All prices
//! are made up.

use options_pricer::table::{has_expiries, read, Source, Table};
use options_pricer::OptionKind::Put;

const MONTH: f64 = 30.0 / 365.0;

/// The layout of a file from the National Stock Exchange of India.
const EXCHANGE: &str = r#"CALLS,,PUTS
,OI,CHNG IN OI,VOLUME,IV,LTP,CHNG,BID QTY,BID,ASK,ASK QTY,STRIKE,BID QTY,BID,ASK,ASK QTY,CHNG,LTP,IV,VOLUME,CHNG IN OI,OI,
,-,-,-,-,-,-,-,-,"1,245.80","1,125","23,400.00","2,250",6.10,6.30,"9,075",-4.15,6.25,18.40,"2,41,330","11,908","31,476",
,"1,204",35,"12,410",14.20,612.00,-41.10,75,608.50,613.50,150,"24,600.00",225,431.20,434.80,75,38.55,433.00,14.90,"8,820",-118,"3,977",
,98,-,41,13.85,551.10,-,300,549.00,553.00,75,"24,650.00",-,-,455.10,300,-,447.35,15.05,212,14,"1,06,050",
"#;

/// Kind, strike, price and error of each quote.
fn summary(table: &Table) -> Vec<(bool, f64, f64, f64)> {
    let round = |x: f64| (1e4 * x).round() / 1e4;
    let quotes = table.quotes.iter();
    quotes
        .map(|q| {
            let put = q.option.kind == Put;
            (put, q.option.strike, round(q.price), round(q.error))
        })
        .collect()
}

#[test]
fn an_exchange_table_is_read() {
    let table = read(EXCHANGE, Some(MONTH)).unwrap();
    assert_eq!(table.source, Source::BidAsk);
    // Nobody bids for the first call and the last put.
    assert_eq!(table.unpriced, 2);
    assert_eq!(
        summary(&table),
        [
            (true, 23400.0, 6.2, 0.1),
            (false, 24600.0, 611.0, 2.5),
            (true, 24600.0, 433.0, 1.8),
            (false, 24650.0, 551.0, 2.0),
        ]
    );
    assert!(table.quotes.iter().all(|q| q.option.expiry == MONTH));
}

/// Copying a table from a web page puts tabs between the cells. The names of
/// the columns can end up on a line each.
#[test]
fn a_copied_table_is_read() {
    let expected = read(EXCHANGE, Some(MONTH)).unwrap();
    let mut lines = EXCHANGE.lines();
    let copied = |line: &str| {
        let mut quoted = false;
        let cells = line.chars().filter_map(|c| match c {
            '"' => {
                quoted = !quoted;
                None
            }
            ',' if !quoted => Some('\t'),
            c => Some(c),
        });
        cells.collect::<String>()
    };
    let above = copied(lines.next().unwrap());
    let names = copied(lines.next().unwrap());
    let numbers: Vec<String> = lines.map(copied).collect();
    let numbers = numbers.join("\n");

    let straight = format!("{above}\n{names}\n{numbers}");
    assert_eq!(read(&straight, Some(MONTH)).unwrap(), expected);

    let scattered = format!("Icon{}Icon", names.replace('\t', "\n"));
    let page = format!(
        "Option chain\nExpiry date\nStrike price\nCALLS\tIcon\tPUTS\n{scattered}\n{numbers}\n\
         Highlighted options are in the money.\n"
    );
    assert_eq!(read(&page, Some(MONTH)).unwrap(), expected);

    // Without one of the last names, those before it stand above the wrong
    // columns, and nothing is guessed.
    let missing = "CHNG IN OI\n";
    let place = page.rfind(missing).unwrap();
    let page = page[..place].to_string() + &page[place + missing.len()..];
    let error = read(&page, Some(MONTH)).unwrap_err();
    assert!(error.message.contains("there is no header"), "{error}");
}

#[test]
fn both_layouts_say_the_same() {
    let list = "\
type,strike,expiry,price
call,90,0.5,12.1
put,90,0.5,1.5
call,100,0.5,5.3
put,100,0.5,4.6
";
    let expected = read(list, None).unwrap();
    assert_eq!((expected.source, expected.unpriced), (Source::Price, 0));
    assert_eq!(expected.quotes.len(), 4);

    // Names in any style and order, other separators, and columns to ignore.
    let spelled_out = "\
Expiry;Price;Option Type;Strike Price;Note
0.5;12.1;CE;90;old
0.5;1.5;PE;90;
0.5;5.3;C;100;
0.5;4.6;P;100;
";
    let tabs = list.replace(",0.5", "").replace(",expiry", "");
    let tabs = tabs.replace(',', "\t");
    let minimal = "call,strike,put\n12.1,90,1.5\n5.3,100,4.6";
    let dated = "\
Expiry Date,Call Price,Strike,Put Price
0.5,12.1,90,1.5
0.5,5.3,100,4.6
";
    let sides_by_name = "\
strike,put_price,callPrice
90,1.5,12.1

100,4.6,5.3
Total,6.1,17.4
";
    for (text, expiry) in [
        (spelled_out, None),
        (&tabs, Some(0.5)),
        (minimal, Some(0.5)),
        (dated, None),
        (sides_by_name, Some(0.5)),
    ] {
        assert_eq!(has_expiries(text), Ok(expiry.is_none()), "{text}");
        assert_eq!(read(text, expiry).unwrap(), expected, "{text}");
    }
}

/// After trading hours there are few buyers and sellers left.
#[test]
fn last_trades_step_in_for_missing_bids() {
    let table = "\
LTP,Bid,Ask,Strike,Bid,Ask,LTP
5.3,5.2,5.4,100,0,0,4.6
0,-,-,105,-,-,7.9
1.4,1.5,1.3,110,,,n/a
";
    let read = read(table, Some(0.5)).unwrap();
    assert_eq!(read.source, Source::LastTrade);
    assert_eq!(read.unpriced, 2);
    let expected = [
        (false, 100.0, 5.3, 0.0),
        (true, 100.0, 4.6, 0.0),
        (true, 105.0, 7.9, 0.0),
        (false, 110.0, 1.4, 0.0),
    ];
    assert_eq!(summary(&read), expected);
}

#[test]
fn mistakes_are_explained() {
    // (text, expiry given, line of the mistake, part of the message)
    for (text, expiry, line, expected) in [
        ("", None, 1, "empty"),
        ("strike,volume\n100,5\n", None, 1, "there is no header"),
        ("strike,price\n100,5\n", None, 1, "no price for calls"),
        ("price,strike\n5,100\n", None, 1, "no price for puts"),
        ("ask,strike,put\n2,100,5", None, 1, "no price for calls"),
        ("bid,bid,ask,strike\n1,2,3,4", None, 1, "`bid` and `bid`"),
        ("call,strike,put\n1,2,3", None, 1, "does not say when"),
        ("call,strike,put\n1,2,3", Some(-1.0), 1, "not in the future"),
    ] {
        let error = read(text, expiry).unwrap_err();
        assert!(error.message.contains(expected), "{error} for {text:?}");
        assert_eq!(error.line, line, "{error} for {text:?}");
    }
    let list = |row: &str| read(&format!("type,strike,expiry,price\n\n{row}\n"), None);
    for (row, expected) in [
        ("call,100,1", "expected 4 fields, found 3"),
        ("call,100,1,8,9", "expected 4 fields, found 5"),
        ("swap,100,1,8", "`swap` is not call or put"),
        ("call,100,1,zero", "price `zero` is not a number"),
        ("call,100,1,-", "price `-` is not a number"),
        ("call,100,0,8", "expiry `0` is not"),
        ("call,100,28-Jan-2027,8", "expiry `28-Jan-2027` is not"),
        ("call,100,20270128,8", "expiry `20270128` means over 100"),
    ] {
        let error = list(row).unwrap_err();
        assert!(error.message.contains(expected), "{error} for {row}");
        assert_eq!(error.line, 3);
    }
    let error = read("type,strike,expiry,price\n", Some(1.0)).unwrap_err();
    assert!(error.message.contains("`expiry` already says"), "{error}");
    let table = |row: &str| {
        read(
            &format!("bid,ask,strike,bid,ask\n1,2,90,3,4\n{row}"),
            Some(1.0),
        )
    };
    for (row, expected) in [
        ("1,2,1O0,3,4", "strike `1O0` is not a number"),
        ("1,2,1,000,3,4", "expected 5 fields, found 6"),
        ("1,2,100,-3,4", "bid `-3` is below zero"),
        ("1,2,90,3,4", "several expiries"),
    ] {
        let error = table(row).unwrap_err();
        assert!(error.message.contains(expected), "{error} for {row}");
        assert_eq!(error.line, 3);
    }
}
