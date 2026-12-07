# Onde a ordem dos conjuntos muda o resultado no Python

Type: research
Status: open

## Question

A geração e as conferências rodam com `PYTHONHASHSEED=0`, o que indica que a ordem de iteração de algum `set` pode mudar os lances oferecidos ou o resultado. Onde isso acontece no motor de referência? É defeito (a ordem deveria ser definida pela regra) ou é inofensivo?

A conferência de regras precisa de uma referência determinística. Por isso a resposta pode exigir uma correção no Python.
