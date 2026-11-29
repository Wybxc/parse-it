#[derive(Debug, PartialEq)]
pub struct Block<'src> {
    pub statements: Vec<Statement<'src>>,
    pub returns: Option<Vec<Expr<'src>>>,
}

#[derive(Debug, PartialEq)]
pub enum Statement<'src> {
    Empty,
    Assign(Vec<Expr<'src>>, Vec<Expr<'src>>),
    Call(Expr<'src>),
    Label(&'src str),
    Goto(&'src str),
    Break,
    Do(Block<'src>),
    While(Expr<'src>, Block<'src>),
    Repeat(Block<'src>, Expr<'src>),
    If(Vec<(Expr<'src>, Block<'src>)>, Option<Block<'src>>),
    NumericFor {
        name: &'src str,
        initial: Expr<'src>,
        limit: Expr<'src>,
        step: Option<Expr<'src>>,
        body: Block<'src>,
    },
    GenericFor(Vec<&'src str>, Vec<Expr<'src>>, Block<'src>),
    Function {
        path: Vec<&'src str>,
        method: Option<&'src str>,
        function: Function<'src>,
    },
    LocalFunction(&'src str, Function<'src>),
    Local(Vec<LocalName<'src>>, Vec<Expr<'src>>),
}

#[derive(Debug, PartialEq)]
pub struct LocalName<'src> {
    pub name: &'src str,
    pub attribute: Option<&'src str>,
}

#[derive(Debug, PartialEq)]
pub struct Function<'src> {
    pub parameters: Vec<&'src str>,
    pub variadic: bool,
    pub body: Block<'src>,
}

pub type Arm<'src> = (Expr<'src>, Block<'src>);

#[derive(Debug, PartialEq)]
pub enum Expr<'src> {
    Nil,
    Bool(bool),
    Number(&'src str),
    String(&'src str),
    Vararg,
    Name(&'src str),
    Group(Box<Self>),
    Index(Box<Self>, Box<Self>),
    Member(Box<Self>, &'src str),
    Call {
        target: Box<Self>,
        method: Option<&'src str>,
        arguments: Vec<Self>,
    },
    Unary(&'src str, Box<Self>),
    Binary(&'src str, Box<Self>, Box<Self>),
    Function(Box<Function<'src>>),
    Table(Vec<TableField<'src>>),
}

impl Expr<'_> {
    pub fn is_variable(&self) -> bool {
        matches!(self, Self::Name(_) | Self::Index(..) | Self::Member(..))
    }

    pub fn is_call(&self) -> bool {
        matches!(self, Self::Call { .. })
    }
}

#[derive(Debug, PartialEq)]
pub enum TableField<'src> {
    Indexed(Expr<'src>, Expr<'src>),
    Named(&'src str, Expr<'src>),
    Value(Expr<'src>),
}

pub enum Suffix<'src> {
    Index(Expr<'src>),
    Member(&'src str),
    Call(Option<&'src str>, Vec<Expr<'src>>),
}

impl<'src> Suffix<'src> {
    pub fn apply(self, base: Expr<'src>) -> Expr<'src> {
        let target = Box::new(base);
        match self {
            Self::Index(key) => Expr::Index(target, Box::new(key)),
            Self::Member(name) => Expr::Member(target, name),
            Self::Call(method, arguments) => Expr::Call {
                target,
                method,
                arguments,
            },
        }
    }
}
